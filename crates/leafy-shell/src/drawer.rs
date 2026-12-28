//! Tablet mode's Start: Launcher3 "all apps" as a bottom sheet.
//!
//! One sheet rising from the bottom edge (28dp top corners), the bottom
//! sheet handle (32×4dp in a 36dp area), a 48dp search field and an A–Z grid
//! of 56dp icons that scrolls under the finger with a fling. Pulled down
//! from the top of the list (or from the handle) it closes; a long press on
//! an icon opens the app menu (open, split screen, bubble).
//!
//! The state machine is pure (positions in, events out) so it is tested
//! without a compositor; `Shell` feeds it pointer events and acts on the
//! events.

use leafy_core::config::{DrawerSearch, GridLook};
use std::time::{Duration, Instant};

use leafy_core::{theme::Theme, Color};
use leafy_render::{
    scene::{Corners, Scene},
    Rect,
    text::{TextEngine, TextQuad},
};

use crate::{apps::AppIndex, iconcache::IconCache, iconfont};

/// Launcher3 `bottom_sheet_handle_area_height` / width / height.
pub const HANDLE_AREA_DP: f32 = 36.0;
pub const HANDLE_W_DP: f32 = 32.0;
pub const HANDLE_H_DP: f32 = 4.0;
/// `all_apps_search_bar_field_height`.
pub const SEARCH_H_DP: f32 = 48.0;
/// Material bottom sheet, extra-large shape.
pub const CORNER_DP: f32 = 28.0;
pub const SIDE_DP: f32 = 24.0;
pub const CELL_W_DP: f32 = 120.0;
pub const CELL_H_DP: f32 = 108.0;
pub const ICON_DP: f32 = 56.0;
pub const MAX_COLS: usize = 6;
/// Android `ViewConfiguration` long-press timeout.
pub const LONG_PRESS: Duration = Duration::from_millis(400);
/// Touch slop before a press becomes a drag.
pub const SLOP_DP: f32 = 8.0;
/// Pulled down this far (or flung down) the sheet closes.
pub const CLOSE_FRACTION: f32 = 0.25;
pub const CLOSE_FLING_DP_S: f32 = 1000.0;
/// Fling decay: v(t) = v0·e^(−k t), so a 3000dp/s fling travels ~860dp.
pub const FLING_DECAY: f32 = 3.5;
/// Launcher popup: M3 Expressive grouped rows.
pub const MENU_W_DP: f32 = 224.0;
pub const MENU_ROW_DP: f32 = 52.0;
pub const MENU_OUTER_DP: f32 = 20.0;
pub const MENU_INNER_DP: f32 = 4.0;
pub const MENU_GAP_DP: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerLayout {
    /// Icon size, px.
    pub icon: f32,
    pub labels: bool,
    pub search_at: DrawerSearch,
    pub screen: Rect,
    /// The sheet at rest (fully open, not pulled).
    pub sheet: Rect,
    /// The backdrop: edge to edge from under the status bar down.
    pub back: Rect,
    pub handle: Rect,
    pub search: Rect,
    /// The scrolling viewport of the grid.
    pub grid: Rect,
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub rows: usize,
    pub content_h: f32,
}

impl DrawerLayout {
    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.grid.h).max(0.0)
    }

    /// The cell of list position `i`, with the list scrolled by `scroll`.
    pub fn cell(&self, i: usize, scroll: f32) -> Rect {
        let col = i % self.cols;
        let row = i / self.cols;
        Rect::new(
            self.grid.x + col as f32 * self.cell_w,
            self.grid.y + row as f32 * self.cell_h - scroll,
            self.cell_w,
            self.cell_h,
        )
    }

    /// List position under (x, y), if it is inside the viewport.
    pub fn index_at(&self, x: f32, y: f32, scroll: f32, count: usize) -> Option<usize> {
        if !self.grid.contains(x, y) {
            return None;
        }
        let col = ((x - self.grid.x) / self.cell_w).floor() as usize;
        let row = ((y - self.grid.y + scroll) / self.cell_h).floor() as usize;
        let i = row * self.cols + col.min(self.cols - 1);
        (i < count).then_some(i)
    }
}

/// The backdrop's top over the content's: it starts just under the status
/// bar (`layout` puts the content 24 dp below it).
const BACK_GAP_DP: f32 = 20.0;

/// `top`: bottom of the status bar; `bottom`: top of the gesture strip.
pub fn layout(screen: Rect, top: f32, bottom: f32, scale: f32, count: usize, look: GridLook, search_at: DrawerSearch) -> DrawerLayout {
    let icon = ICON_DP * look.icon;
    let (want_w, max_cols) = (CELL_W_DP + (icon - ICON_DP).max(0.0), if look.cols > 0 { look.cols as usize } else { MAX_COLS });
    let side = SIDE_DP * scale;
    let margin = 32.0 * scale;
    let sheet_w = (max_cols as f32 * want_w * scale + 2.0 * side).min(screen.w - 2.0 * margin).max(200.0 * scale);
    let sheet_y = top + 24.0 * scale;
    let sheet = Rect::new(screen.x + (screen.w - sheet_w) * 0.5, sheet_y, sheet_w, (screen.bottom() - sheet_y).max(0.0));
    let handle = Rect::new(
        sheet.x + (sheet.w - HANDLE_W_DP * scale) * 0.5,
        sheet.y + (HANDLE_AREA_DP - HANDLE_H_DP) * 0.5 * scale,
        HANDLE_W_DP * scale,
        HANDLE_H_DP * scale,
    );
    let head = sheet.y + HANDLE_AREA_DP * scale;
    let search_h = SEARCH_H_DP * scale;
    let field_y = if search_at == DrawerSearch::Bottom { bottom - search_h - 8.0 * scale } else { head };
    let search = Rect::new(sheet.x + side, field_y, sheet.w - 2.0 * side, search_h);
    let inner = sheet.w - 2.0 * side;
    let cols = if look.cols > 0 { max_cols } else { ((inner / (want_w * scale)).floor() as usize).clamp(3, MAX_COLS) };
    let cell_w = inner / cols as f32;
    let icon = (icon * scale).min(cell_w - 8.0 * scale).max(16.0 * scale);
    let cell_h = icon + (CELL_H_DP - ICON_DP - if look.labels { 0.0 } else { 24.0 }) * scale;
    let grid_y = if search_at == DrawerSearch::Top { search.bottom() + 16.0 * scale } else { head };
    let grid_end = if search_at == DrawerSearch::Bottom { search.y - 12.0 * scale } else { bottom };
    let grid = Rect::new(sheet.x + side, grid_y, inner, (grid_end - grid_y).max(cell_h));
    let rows = count.div_ceil(cols);
    let content_h = rows as f32 * cell_h + 16.0 * scale;
    let back_y = sheet.y - BACK_GAP_DP * scale;
    let back = Rect::new(screen.x, back_y, screen.w, (screen.bottom() - back_y).max(0.0));
    DrawerLayout { screen, sheet, back, handle, search, grid, cols, cell_w, cell_h, rows, content_h, icon, labels: look.labels, search_at }
}

/// iOS App Library: square tiles, three apps and a cluster of four small
/// icons that opens the category; the category name under the tile.
pub const TILE_DP: f32 = 150.0;
pub const TILE_GAP_DP: f32 = 24.0;
pub const TILE_LABEL_DP: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileGrid {
    pub cols: usize,
    pub tile: f32,
    pub gap: f32,
    pub row_h: f32,
    pub pad: f32,
}

pub fn tile_grid(l: &DrawerLayout, scale: f32) -> TileGrid {
    let gap = TILE_GAP_DP * scale;
    let cols = (((l.grid.w + gap) / (TILE_DP * scale + gap)).floor() as usize).clamp(2, 5);
    let tile = (l.grid.w - gap * (cols as f32 - 1.0)) / cols as f32;
    TileGrid { cols, tile, gap, row_h: tile + TILE_LABEL_DP * scale + 8.0 * scale, pad: (tile * 0.09).round() }
}

impl TileGrid {
    pub fn tile(&self, l: &DrawerLayout, i: usize, scroll: f32) -> Rect {
        let (col, row) = (i % self.cols, i / self.cols);
        Rect::new(l.grid.x + col as f32 * (self.tile + self.gap), l.grid.y + row as f32 * self.row_h - scroll, self.tile, self.tile)
    }

    /// One of the four places in a tile (0 1 / 2 3).
    pub fn slot(&self, tile: Rect, k: usize) -> Rect {
        let s = (tile.w - 3.0 * self.pad) / 2.0;
        Rect::new(tile.x + self.pad + (k % 2) as f32 * (s + self.pad), tile.y + self.pad + (k / 2) as f32 * (s + self.pad), s, s)
    }

    pub fn content_h(&self, n: usize) -> f32 {
        n.div_ceil(self.cols) as f32 * self.row_h
    }

    /// Tile index and slot under (x, y).
    pub fn hit(&self, l: &DrawerLayout, x: f32, y: f32, scroll: f32) -> Option<(usize, usize)> {
        if !l.grid.contains(x, y) {
            return None;
        }
        let col = ((x - l.grid.x) / (self.tile + self.gap)).floor() as usize;
        let row = ((y - l.grid.y + scroll) / self.row_h).floor() as usize;
        if col >= self.cols {
            return None;
        }
        let i = row * self.cols + col;
        let tile = self.tile(l, i, scroll);
        if !tile.contains(x, y) {
            return None;
        }
        let slot = (0..4).find(|&k| {
            let r = self.slot(tile, k);
            // The padding between slots belongs to the nearest one.
            Rect::new(r.x - self.pad * 0.5, r.y - self.pad * 0.5, r.w + self.pad, r.h + self.pad).contains(x, y)
        })?;
        Some((i, slot))
    }
}

/// The back button that replaces the search field inside a category.
pub fn back_rect(l: &DrawerLayout) -> Rect {
    Rect::new(l.search.x, l.search.y, l.search.h, l.search.h)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Open,
    Split,
    Bubble,
    AddHome,
    /// Pin to the dock (or unpin when it is there: see `Menu::docked`).
    Dock,
    /// The store asks, then removes it.
    Uninstall,
    /// Close its windows (only the desktop's icon menu has it).
    Close,
    /// A shortcut to it among the desktop's icons.
    AddDesk,
    /// Among the start menu's tiles, or no more.
    Pin,
    Unpin,
    /// Out of every list of apps.
    Hide,
    // Icons on the desktop (`desk`).
    Rename,
    Cut,
    Copy,
    Bin,
    Trust,
    NewFolder,
    NewFile,
    Paste,
    Undo,
    Arrange,
    Folder,
    Terminal,
    Wallpaper,
    Settings,
    // Widgets on the desktop (`deskw`).
    Widgets,
    Widget(crate::homewidgets::Kind),
    DropWidget,
    /// Of a running app: its windows over the others / on every desktop;
    /// whether that is so now.
    OnTop(bool),
    Everywhere(bool),
}

impl MenuItem {
    pub const ALL: [MenuItem; 8] = [MenuItem::Open, MenuItem::AddHome, MenuItem::Dock, MenuItem::Split, MenuItem::Bubble, MenuItem::Rename, MenuItem::Hide, MenuItem::Uninstall];

    pub fn label(self) -> &'static str {
        match self {
            MenuItem::Open => leafy_core::i18n::t("Open"),
            MenuItem::Split => leafy_core::i18n::t("Split screen"),
            MenuItem::Bubble => leafy_core::i18n::t("Bubble"),
            MenuItem::AddHome => leafy_core::i18n::t("Add to Home screen"),
            MenuItem::Dock => leafy_core::i18n::t("Add to dock"),
            MenuItem::Uninstall => leafy_core::i18n::t("Uninstall"),
            MenuItem::Close => leafy_core::i18n::t("Close"),
            MenuItem::OnTop(on) => leafy_core::i18n::t(if on { "No longer on top" } else { "Always on top" }),
            MenuItem::Everywhere(on) => leafy_core::i18n::t(if on { "On one desktop only" } else { "On every desktop" }),
            MenuItem::AddDesk => leafy_core::i18n::t("Add to desktop"),
            MenuItem::Hide => leafy_core::i18n::t("Hide"),
            MenuItem::Pin => leafy_core::i18n::t("Pin to Start"),
            MenuItem::Unpin => leafy_core::i18n::t("Unpin from Start"),
            MenuItem::Rename => leafy_core::i18n::t("Rename"),
            MenuItem::Cut => leafy_core::i18n::t("Cut out"),
            MenuItem::Copy => leafy_core::i18n::t("Copy"),
            MenuItem::Bin => leafy_core::i18n::t("Move to Trash"),
            MenuItem::Trust => leafy_core::i18n::t("Allow starting it"),
            MenuItem::NewFolder => leafy_core::i18n::t("New folder"),
            MenuItem::NewFile => leafy_core::i18n::t("New text file"),
            MenuItem::Paste => leafy_core::i18n::t("Paste"),
            MenuItem::Undo => leafy_core::i18n::t("Undo"),
            MenuItem::Arrange => leafy_core::i18n::t("Tidy up the icons"),
            MenuItem::Folder => leafy_core::i18n::t("Open the desktop folder"),
            MenuItem::Terminal => leafy_core::i18n::t("Open in terminal"),
            MenuItem::Wallpaper => leafy_core::i18n::t("Wallpaper"),
            MenuItem::Settings => leafy_core::i18n::t("Settings"),
            MenuItem::Widgets => leafy_core::i18n::t("Add a widget"),
            MenuItem::Widget(k) => k.label(),
            MenuItem::DropWidget => leafy_core::i18n::t("Remove the widget"),
        }
    }

    /// The Dock row says what it will do.
    pub fn label_for(self, docked: bool) -> &'static str {
        match self {
            MenuItem::Dock if docked => leafy_core::i18n::t("Remove from dock"),
            _ => self.label(),
        }
    }

    pub fn icon_for(self, docked: bool) -> char {
        match self {
            MenuItem::Dock if docked => iconfont::material(iconfont::glyph::MINUS).unwrap_or(iconfont::glyph::MINUS),
            _ => self.icon(),
        }
    }

    pub fn icon(self) -> char {
        match self {
            MenuItem::Open => iconfont::mat::OPEN_IN_NEW,
            MenuItem::Split => iconfont::mat::VERTICAL_SPLIT,
            MenuItem::Bubble => iconfont::mat::BUBBLE,
            MenuItem::AddHome => iconfont::mat::APPS,
            MenuItem::Dock => iconfont::material(iconfont::glyph::PLUS).unwrap_or(iconfont::glyph::PLUS),
            MenuItem::Close => iconfont::material(iconfont::glyph::X).unwrap_or(iconfont::glyph::X),
            MenuItem::Uninstall | MenuItem::Bin => leafy_apps::icon::TRASH,
            MenuItem::AddDesk | MenuItem::Folder => leafy_apps::icon::FOLDER,
            MenuItem::Hide => leafy_apps::icon::EYE_SLASH,
            MenuItem::Pin => iconfont::glyph::PLUS,
            MenuItem::Unpin => iconfont::glyph::MINUS,
            MenuItem::Rename => iconfont::glyph::PENCIL,
            MenuItem::Cut => leafy_apps::icon::SCISSORS,
            MenuItem::Copy => leafy_apps::icon::COPY,
            MenuItem::Trust => iconfont::glyph::PLAY,
            MenuItem::NewFolder => leafy_apps::icon::FOLDER_PLUS,
            MenuItem::NewFile => leafy_apps::icon::FILE_TEXT,
            MenuItem::Paste => leafy_apps::icon::CLIPBOARD,
            MenuItem::Undo => iconfont::glyph::ARROW_LEFT,
            MenuItem::Arrange => leafy_apps::icon::SQUARES_FOUR,
            MenuItem::Terminal => iconfont::glyph::TERMINAL,
            MenuItem::Wallpaper => iconfont::glyph::IMAGE,
            MenuItem::Settings => iconfont::glyph::GEAR,
            MenuItem::Widgets => leafy_apps::icon::SQUARES_FOUR,
            MenuItem::Widget(k) => k.glyph(),
            MenuItem::DropWidget => leafy_apps::icon::TRASH,
            MenuItem::OnTop(_) => '\u{e3e2}',
            MenuItem::Everywhere(_) => leafy_apps::icon::SQUARES_FOUR,
        }
    }

    /// Its icon is a Phosphor one (no Material sign was picked by hand).
    fn is_phosphor(self) -> bool {
        !matches!(self, MenuItem::Open | MenuItem::Split | MenuItem::Bubble | MenuItem::AddHome | MenuItem::Dock | MenuItem::Close)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    /// App index (into `AppIndex::entries`).
    pub app: usize,
    pub rows: Vec<(Rect, MenuItem)>,
    pub opened: Instant,
    /// The app is pinned to the dock: the Dock row removes it.
    pub docked: bool,
}

impl Menu {
    pub fn bounds(&self) -> Rect {
        let first = self.rows.first().map(|r| r.0).unwrap_or_default();
        self.rows.iter().fold(first, |b, r| leafy_render::scene::union(b, r.0))
    }
}

/// Rows of the long-press menu next to the icon `cell`: below it when it
/// fits above the gesture strip, otherwise above, kept inside the sheet.
/// Widen a menu's rows to `need` (never narrower), kept inside `span`.
pub fn fit_menu_width<T>(rows: &mut [(Rect, T)], need: f32, span: (f32, f32)) {
    let Some(w) = rows.first().map(|r| r.0.w) else { return };
    if need <= w + 0.5 {
        return;
    }
    let w = need.min(span.1 - span.0);
    let cx = rows[0].0.x + rows[0].0.w * 0.5;
    let x = (cx - w * 0.5).clamp(span.0, (span.1 - w).max(span.0));
    for (r, _) in rows.iter_mut() {
        r.x = x;
        r.w = w;
    }
}

pub fn menu_rows(cell: Rect, l: &DrawerLayout, scale: f32) -> Vec<(Rect, MenuItem)> {
    let w = MENU_W_DP * scale;
    let row = MENU_ROW_DP * scale;
    let gap = MENU_GAP_DP * scale;
    let n = MenuItem::ALL.len() as f32;
    let h = n * row + (n - 1.0) * gap;
    // Under the label, never over it.
    let below = cell.bottom() - 4.0 * scale;
    let y = if below + h <= l.grid.bottom() { below } else { (cell.y - 8.0 * scale - h).max(l.sheet.y) };
    let x = (cell.x + (cell.w - w) * 0.5).clamp(l.sheet.x + 8.0 * scale, l.sheet.right() - 8.0 * scale - w);
    MenuItem::ALL
        .iter()
        .enumerate()
        .map(|(i, item)| (Rect::new(x, y + i as f32 * (row + gap), w, row), *item))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressMode {
    /// Not moved past the slop yet: a tap or a long press.
    Pending,
    Scroll,
    /// Dragging the whole sheet down.
    Pull,
    /// Already used (the long press opened the menu).
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    pub x: f32,
    pub y: f32,
    pub at: Instant,
    pub start_scroll: f32,
    pub mode: PressMode,
    /// App index under the press.
    pub app: Option<usize>,
    /// Category tile cluster under the press (opens the category).
    pub folder: Option<usize>,
    /// The pressed icon, where the long-press menu attaches.
    pub rect: Option<Rect>,
    /// The press began on the handle or the search field: down pulls.
    pub header: bool,
    pub last_y: f32,
    pub last_at: Instant,
    /// Finger speed along y, px/s (positive = down).
    pub vy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawerEvent {
    None,
    Launch(usize),
    /// The search field was tapped.
    Typing,
    Close,
    Item(MenuItem, usize),
}

#[derive(Clone, Debug, Default)]
pub struct Drawer {
    pub scroll: f32,
    /// Fling speed of the list, px/s (positive scrolls further down).
    pub velocity: f32,
    /// Wheel distance not yet scrolled.
    wheel_left: f32,
    pub press: Option<Press>,
    /// How far the sheet is pulled down, px.
    pub pull: f32,
    pub menu: Option<Menu>,
    /// When the list last moved (the scrollbar shows for a moment).
    pub scrolled_at: Option<Instant>,
    /// Layout of the last paint, for hit testing.
    pub layout: Option<DrawerLayout>,
    /// List of app indices in display order, from the last paint.
    pub order: Vec<usize>,
    /// Categories view: the open category (`AppCategory::ALL` index).
    pub category: Option<usize>,
    /// Categories view, from the last paint: the tile grid (when the tiles
    /// are showing) and each tile's category with its apps, A–Z.
    pub tile_grid: Option<TileGrid>,
    pub tiles: Vec<(usize, Vec<usize>)>,
    /// Going into a category (true) or back out, when, and the tile it
    /// grows out of / shrinks back into.
    pub cat_switch: Option<(Instant, bool, Option<Rect>)>,
}

/// How long going into a category (or back out) takes, s.
const CAT_SWITCH_S: f32 = 0.34;

impl Drawer {
    pub fn reset(&mut self) {
        let layout = self.layout;
        *self = Drawer::default();
        self.layout = layout;
    }

    /// Open category `c` (None: back to the tiles), animated.
    pub fn set_category(&mut self, c: Option<usize>, now: Instant) {
        if c == self.category {
            return;
        }
        // The tile of the category going in or coming back out.
        let cat = c.or(self.category);
        let tile = match (self.tile_grid, self.layout) {
            (Some(g), Some(l)) => self.tiles.iter().position(|(k, _)| Some(*k) == cat).map(|i| g.tile(&l, i, self.scroll)),
            _ => None,
        };
        let tile = tile.or(self.cat_switch.and_then(|(_, _, t)| t));
        self.cat_switch = Some((now, c.is_some(), tile));
        self.category = c;
        self.scroll = 0.0;
    }

    /// Progress of the category switch, eased (None: none running).
    fn cat_progress(&self, now: Instant) -> Option<(f32, bool, Option<Rect>)> {
        let (at, into, tile) = self.cat_switch?;
        let t = now.saturating_duration_since(at).as_secs_f32() / CAT_SWITCH_S;
        if t >= 1.0 {
            return None;
        }
        // Emphasized decelerate, roughly.
        let e = 1.0 - (1.0 - t).powi(4);
        Some((e, into, tile))
    }

    pub fn is_moving(&self) -> bool {
        self.cat_switch.is_some_and(|(at, _, _)| at.elapsed().as_secs_f32() < CAT_SWITCH_S + 0.02)
            || self.velocity.abs() > 0.5
            || self.wheel_left != 0.0
            || (self.press.is_none() && self.pull > 0.5)
            || self.press.is_some_and(|p| p.mode == PressMode::Pending && p.app.is_some())
            || self.scrolled_at.is_some_and(|t| t.elapsed() < Duration::from_millis(900))
    }

    fn clamp_scroll(&mut self) {
        let max = self.layout.map(|l| l.max_scroll()).unwrap_or(0.0);
        if self.scroll < 0.0 || self.scroll > max {
            self.scroll = self.scroll.clamp(0.0, max);
            self.velocity = 0.0;
            self.wheel_left = 0.0;
        }
    }

    /// A press at (x, y). `true` when the drawer used it (always, while it
    /// is open: the sheet and its scrim are modal).
    pub fn press(&mut self, x: f32, y: f32, now: Instant) -> DrawerEvent {
        let Some(l) = self.layout else { return DrawerEvent::None };
        if let Some(menu) = self.menu.take() {
            // A tap on a row acts on release; anywhere else only closes it.
            if let Some((_, item)) = menu.rows.iter().find(|(r, _)| r.contains(x, y)) {
                let event = DrawerEvent::Item(*item, menu.app);
                self.press = None;
                return event;
            }
            self.press = Some(Press { x, y, at: now, start_scroll: self.scroll, mode: PressMode::Done, app: None, folder: None, rect: None, header: false, last_y: y, last_at: now, vy: 0.0 });
            return DrawerEvent::None;
        }
        // Only above the backdrop (the status bar) closes it.
        if y < l.back.y + self.pull {
            return DrawerEvent::Close;
        }
        self.velocity = 0.0;
        self.wheel_left = 0.0;
        // Inside a category: the back button in the header.
        if self.category.is_some() && back_rect(&l).contains(x, y) {
            self.set_category(None, now);
            self.press = None;
            return DrawerEvent::None;
        }
        let (mut app, mut folder, mut rect) = (None, None, None);
        if let Some(g) = self.tile_grid {
            if let Some((ti, slot)) = g.hit(&l, x, y, self.scroll) {
                if let Some((cat, apps)) = self.tiles.get(ti) {
                    let tile = g.tile(&l, ti, self.scroll);
                    if slot == 3 && apps.len() > 4 {
                        folder = Some(*cat);
                    } else if let Some(&a) = apps.get(slot) {
                        app = Some(a);
                        rect = Some(g.slot(tile, slot));
                    }
                }
            }
        } else if let Some(i) = l.index_at(x, y, self.scroll, self.order.len()) {
            app = self.order.get(i).copied();
            rect = Some(l.cell(i, self.scroll));
        }
        let header = y < l.grid.y.max(l.handle.bottom()) + self.pull;
        self.press = Some(Press { x, y, at: now, start_scroll: self.scroll, mode: PressMode::Pending, app, folder, rect, header, last_y: y, last_at: now, vy: 0.0 });
        DrawerEvent::None
    }

    pub fn motion(&mut self, x: f32, y: f32, now: Instant, scale: f32) {
        let Some(mut p) = self.press else { return };
        let dt = now.duration_since(p.last_at).as_secs_f32();
        // The lift arrives where the last move was: not a stop.
        if dt > 0.0005 && ((y - p.last_y).abs() > 0.01 || dt > 0.04) {
            let inst = (y - p.last_y) / dt;
            p.vy = if dt > 0.08 { inst } else { p.vy * 0.4 + inst * 0.6 };
            p.last_y = y;
            p.last_at = now;
        }
        let (dx, dy) = (x - p.x, y - p.y);
        let slop = SLOP_DP * scale;
        if p.mode == PressMode::Pending && (dx.abs() > slop || dy.abs() > slop) {
            p.mode = if dy.abs() < dx.abs() {
                PressMode::Done
            } else if dy > 0.0 && (p.header || self.scroll <= 0.5) {
                PressMode::Pull
            } else {
                PressMode::Scroll
            };
        }
        match p.mode {
            PressMode::Scroll => {
                let want = p.start_scroll - dy;
                if want < 0.0 && !p.header {
                    // Past the top the list hands over to the sheet.
                    self.scroll = 0.0;
                    self.pull = -want;
                } else {
                    self.pull = 0.0;
                    self.scroll = want;
                    self.clamp_scroll();
                }
                self.scrolled_at = Some(now);
            }
            PressMode::Pull => {
                self.pull = (dy - slop).max(0.0);
            }
            PressMode::Pending | PressMode::Done => {}
        }
        self.press = Some(p);
    }

    pub fn release(&mut self, x: f32, y: f32, now: Instant, scale: f32) -> DrawerEvent {
        self.motion(x, y, now, scale);
        let Some(p) = self.press.take() else { return DrawerEvent::None };
        let Some(l) = self.layout else { return DrawerEvent::None };
        // A finger that stopped before lifting does not fling.
        let vy = if now.duration_since(p.last_at) > Duration::from_millis(80) { 0.0 } else { p.vy };
        match p.mode {
            PressMode::Pending => {
                if let Some(cat) = p.folder {
                    // iOS: the small icons open the whole category.
                    self.set_category(Some(cat), now);
                    return DrawerEvent::None;
                }
                match p.app {
                    Some(app) => DrawerEvent::Launch(app),
                    None if self.category.is_none() && l.search_at != DrawerSearch::Hidden && l.search.contains(p.x, p.y) => DrawerEvent::Typing,
                    None => DrawerEvent::None,
                }
            }
            PressMode::Done => DrawerEvent::None,
            PressMode::Scroll | PressMode::Pull => {
                let down_fling = vy > CLOSE_FLING_DP_S * scale;
                if self.pull > 0.0 && (self.pull > l.sheet.h * CLOSE_FRACTION || down_fling) {
                    if self.category.is_some() {
                        // Pulled down inside a category: back to the tiles.
                        self.set_category(None, now);
                        return DrawerEvent::None;
                    }
                    return DrawerEvent::Close;
                }
                if p.mode == PressMode::Scroll && self.pull <= 0.0 {
                    self.velocity = -vy;
                }
                DrawerEvent::None
            }
        }
    }

    /// The wheel: `notches` > 0 scrolls down.
    pub fn wheel(&mut self, notches: f32, scale: f32, now: Instant) {
        self.velocity = 0.0;
        if notches.abs() < 0.99 {
            // A touchpad: followed exactly.
            self.scroll += notches * 72.0 * scale;
            self.clamp_scroll();
        } else {
            let d = notches * 96.0 * scale;
            self.wheel_left = if self.wheel_left * d < 0.0 { d } else { self.wheel_left + d };
        }
        self.scrolled_at = Some(now);
    }

    /// Advance the fling and the pull spring; a long press opens the menu
    /// (returns `true` then, so the caller redraws).
    pub fn tick(&mut self, now: Instant, dt: f32, scale: f32) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        if self.wheel_left != 0.0 {
            let d = if self.wheel_left.abs() < 0.5 { self.wheel_left } else { self.wheel_left * (1.0 - (-15.0 * dt).exp()) };
            self.wheel_left -= d;
            self.scroll += d;
            self.clamp_scroll();
            self.scrolled_at = Some(now);
        }
        if self.velocity != 0.0 {
            self.scroll += self.velocity * dt;
            self.velocity *= (-FLING_DECAY * dt).exp();
            if self.velocity.abs() < 30.0 * scale {
                self.velocity = 0.0;
            }
            self.clamp_scroll();
            self.scrolled_at = Some(now);
        }
        if self.press.is_none() && self.pull > 0.0 {
            self.pull *= (-18.0 * dt).exp();
            if self.pull < 0.5 {
                self.pull = 0.0;
            }
        }
        if let (Some(p), Some(l)) = (self.press, self.layout) {
            if p.mode == PressMode::Pending && now.duration_since(p.at) >= LONG_PRESS {
                if let (Some(app), Some(cell)) = (p.app, p.rect) {
                    self.menu = Some(Menu { app, rows: menu_rows(cell, &l, scale), opened: now, docked: false });
                    self.press = Some(Press { mode: PressMode::Done, ..p });
                    return true;
                }
            }
        }
        false
    }
}

/// The search field, the back button and the category tiles: one see-through
/// surface on the sheet, so they read as one family.
fn field_bg(theme: &Theme) -> Color {
    theme.roles.container_highest.with_alpha(0.62)
}

/// The categories view: one translucent square per category with three
/// apps and a cluster of the next four (iOS App Library), its name below.
#[allow(clippy::too_many_arguments)]
fn paint_tiles(
    drawer: &Drawer,
    l: &DrawerLayout,
    tg: TileGrid,
    apps: &AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    use crate::apps::AppCategory;
    let g = l.grid;
    let fade = 24.0 * scale;
    let label_px = 13.0 * scale;
    for (i, (cat, list)) in drawer.tiles.iter().enumerate() {
        let tile = tg.tile(l, i, drawer.scroll);
        if tile.bottom() + TILE_LABEL_DP * scale < g.y || tile.y > g.bottom() {
            continue;
        }
        let mid = tile.y + tile.h * 0.5;
        let alpha = ((mid - g.y + tile.h * 0.35) / fade).min((g.bottom() - mid + tile.h * 0.35) / fade).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            continue;
        }
        let start = scene.cmds.len();
        scene.push_solid(tile, tile.w * 0.2, field_bg(theme));
        let big = if list.len() > 4 { 3 } else { list.len() };
        for k in 0..big {
            let Some(app) = apps.entries.get(list[k]) else { continue };
            let r = tg.slot(tile, k);
            let pressed = drawer.press.is_some_and(|p| p.mode == PressMode::Pending && p.app == Some(list[k]))
                || drawer.menu.as_ref().is_some_and(|m| m.app == list[k]);
            let r = if pressed { Rect::new(r.x + r.w * 0.04, r.y + r.h * 0.04, r.w * 0.92, r.h * 0.92) } else { r };
            crate::shell::paint_app_icon(r, app, icon_cache, theme, text, scene);
        }
        if list.len() > 4 {
            // The cluster: up to four small icons in the last place.
            let slot = tg.slot(tile, 3);
            let gap = (slot.w * 0.1).round();
            let s = (slot.w - gap) / 2.0;
            for (k, &a) in list.iter().skip(3).take(4).enumerate() {
                let Some(app) = apps.entries.get(a) else { continue };
                let r = Rect::new(slot.x + (k % 2) as f32 * (s + gap), slot.y + (k / 2) as f32 * (s + gap), s, s);
                crate::shell::paint_app_icon(r, app, icon_cache, theme, text, scene);
            }
        }
        let name = leafy_core::i18n::t(AppCategory::ALL[(*cat).min(AppCategory::ALL.len() - 1)].label());
        let name = text.fit(name, crate::fonts::MEDIUM, label_px, tile.w);
        let w = text.measure(&name, crate::fonts::MEDIUM, label_px);
        quads.clear();
        text.layout(&name, crate::fonts::MEDIUM, label_px, tile.x + (tile.w - w) * 0.5, tile.bottom() + 8.0 * scale + label_px, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(g));
        if alpha < 0.999 {
            scene.fade_from(start, alpha);
        }
    }
}

/// Paint the drawer at open progress `t` (0 closed … 1 open).
#[allow(clippy::too_many_arguments)]
pub fn paint(
    drawer: &mut Drawer,
    l: DrawerLayout,
    t: f32,
    query: &str,
    order: &[usize],
    apps: &AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    now: Instant,
    categories: bool,
    fill: f32,
) {
    use crate::apps::AppCategory;
    let mut l = l;
    // A category's name and a search without its field need the top strip.
    let head = l.sheet.y + HANDLE_AREA_DP * scale;
    let in_category = categories && query.is_empty() && drawer.category.is_some();
    if (in_category && l.search_at != DrawerSearch::Top) || (l.search_at == DrawerSearch::Hidden && !query.is_empty()) {
        let end = if in_category && l.search_at == DrawerSearch::Bottom { l.search.bottom() } else { l.grid.bottom() };
        l.search.y = head;
        l.grid.y = l.search.bottom() + 16.0 * scale;
        l.grid.h = (end - l.grid.y).max(l.cell_h);
    }
    let cat_of = |a: usize| apps.entries.get(a).map(|e| AppCategory::of(&e.categories));
    // Searching always shows the flat list; otherwise the tiles, or one
    // category's apps.
    let tiles_view = categories && query.is_empty() && drawer.category.is_none();
    let open_cat = if categories && query.is_empty() { drawer.category } else { None };
    if !categories || !query.is_empty() {
        drawer.category = None;
    }
    let list: Vec<usize> = match open_cat {
        Some(c) => order.iter().copied().filter(|&a| cat_of(a) == Some(AppCategory::ALL[c.min(AppCategory::ALL.len() - 1)])).collect(),
        None => order.to_vec(),
    };
    if tiles_view {
        let tiles: Vec<(usize, Vec<usize>)> = AppCategory::ALL
            .iter()
            .enumerate()
            .map(|(ci, c)| (ci, order.iter().copied().filter(|&a| cat_of(a) == Some(*c)).collect::<Vec<usize>>()))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        let g = tile_grid(&l, scale);
        l.content_h = g.content_h(tiles.len()) + 16.0 * scale;
        drawer.tile_grid = Some(g);
        drawer.tiles = tiles;
    } else {
        drawer.tile_grid = None;
        drawer.tiles.clear();
        l.rows = list.len().div_ceil(l.cols);
        l.content_h = l.rows as f32 * l.cell_h + 16.0 * scale;
    }
    drawer.layout = Some(l);
    drawer.order.clear();
    drawer.order.extend_from_slice(&list);
    let order: &[usize] = &list;
    let t = t.clamp(0.0, 1.0);
    if t <= 0.001 {
        return;
    }
    // M3 scrim (32 %), lighter as the sheet is pulled away.
    let pulled = (drawer.pull / l.sheet.h.max(1.0)).clamp(0.0, 1.0);
    scene.push_solid(l.screen, 0.0, theme.roles.scrim.with_alpha(0.32 * t * (1.0 - pulled)));
    let dy = (1.0 - t) * l.screen.h + drawer.pull;
    let start = scene.cmds.len();
    // Android's all apps: edge to edge under the status bar (which stays
    // visible), rounded at the top; the content keeps its column.
    let back = l.back;
    let sheet = l.sheet;
    let corner = CORNER_DP * scale;
    let corners = Corners { tl: corner, tr: corner, br: 0.0, bl: 0.0 };
    // Denser than the small panels: a whole screen of apps over the
    // wallpaper needs a calm backdrop (Launcher3's all-apps scrim).
    let mut glass = crate::panel_glass(theme, theme.roles.container, 0.97);
    glass.opacity = (glass.opacity * 1.45).clamp(glass.opacity, 0.92) * fill;
    scene.push_glass_corners(back, corners, glass);
    scene.push_solid(l.handle, l.handle.h * 0.5, theme.roles.on_surface_variant.with_alpha(0.4));

    let s = l.search;
    // Everything that changes when a category opens or closes: header and
    // grid grow out of the tapped tile (and the tiles come back the same way).
    let content = scene.cmds.len();
    if let Some(c) = open_cat {
        // Inside a category: back button and its name.
        let b = back_rect(&l);
        crate::pane(scene, theme, b, leafy_render::Corners::uniform(b.w * 0.5), field_bg(theme));
        let isz = 24.0 * scale;
        iconfont::draw_mat(scene, text, Rect::new(b.x + (b.w - isz) * 0.5, b.y + (b.h - isz) * 0.5, isz, isz), iconfont::mat::CHEVRON_LEFT, false, theme.roles.on_surface);
        let px = 22.0 * scale;
        quads.clear();
        let name = leafy_core::i18n::t(AppCategory::ALL[c.min(AppCategory::ALL.len() - 1)].label());
        text.layout(name, crate::fonts::MEDIUM, px, b.right() + 16.0 * scale, s.y + s.h * 0.5 + px * 0.36, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(s));
    } else if l.search_at != DrawerSearch::Hidden || !query.is_empty() {
    // Search field: inactive, so fully round.
    crate::pane(scene, theme, s, leafy_render::Corners::uniform(s.h * 0.5), field_bg(theme));
    let icon = 24.0 * scale;
    iconfont::draw_mat(scene, text, Rect::new(s.x + 16.0 * scale, s.y + (s.h - icon) * 0.5, icon, icon), iconfont::mat::SEARCH, false, theme.roles.on_surface_variant);
    let px = 16.0 * scale;
    let (label, color) = if query.is_empty() {
        (leafy_core::i18n::t("Search apps"), theme.roles.on_surface_variant)
    } else {
        (query, theme.roles.on_surface)
    };
    let tx = s.x + 52.0 * scale;
    let label = text.fit(label, crate::fonts::REGULAR, px, s.right() - 20.0 * scale - tx);
    quads.clear();
    let end = text.layout(&label, crate::fonts::REGULAR, px, tx, s.y + s.h * 0.5 + px * 0.36, color, quads);
    scene.push_text(quads, Some(s));
    if !query.is_empty() {
        // Caret: the field always has the keyboard while the drawer is open.
        scene.push_solid(Rect::new(end + 2.0 * scale, s.y + 14.0 * scale, 2.0 * scale, s.h - 28.0 * scale), scale, theme.roles.primary);
    }
    }

    if let Some(tg) = drawer.tile_grid {
        paint_tiles(drawer, &l, tg, apps, icon_cache, theme, text, quads, scene, scale);
    }
    // The grid. Rows crossing the top or bottom of the viewport fade out
    // (Launcher3 fades the list under its header).
    let g = l.grid;
    let fade = 24.0 * scale;
    let first_row = (drawer.scroll / l.cell_h).floor().max(0.0) as usize;
    let last_row = ((drawer.scroll + g.h) / l.cell_h).ceil() as usize;
    let label_px = 13.0 * scale;
    let visible = if drawer.tile_grid.is_some() { 0..0 } else { (first_row * l.cols)..((last_row + 1) * l.cols).min(order.len()) };
    for i in visible {
        let Some(app) = apps.entries.get(order[i]) else { continue };
        let cell = l.cell(i, drawer.scroll);
        let icon_sz = l.icon;
        let icon = Rect::new(cell.x + (cell.w - icon_sz) * 0.5, cell.y + 8.0 * scale, icon_sz, icon_sz);
        let mid = icon.y + icon.h * 0.5;
        let alpha = ((mid - g.y) / fade).min((g.bottom() - mid) / fade).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            continue;
        }
        let cell_start = scene.cmds.len();
        let pressed = drawer.press.is_some_and(|p| p.mode == PressMode::Pending && p.app == Some(order[i]))
            || drawer.menu.as_ref().is_some_and(|m| m.app == order[i]);
        if pressed {
            scene.push_solid(Rect::new(cell.x + 4.0 * scale, cell.y, cell.w - 8.0 * scale, cell.h - 4.0 * scale), 20.0 * scale, theme.roles.on_surface.with_alpha(0.08));
        }
        crate::shell::paint_app_icon(icon, app, icon_cache, theme, text, scene);
        if l.labels {
        let name = text.fit(&app.name, crate::fonts::REGULAR, label_px, cell.w - 12.0 * scale);
        let w = text.measure(&name, crate::fonts::REGULAR, label_px);
        quads.clear();
        text.layout(&name, crate::fonts::REGULAR, label_px, cell.x + (cell.w - w) * 0.5, icon.bottom() + 8.0 * scale + label_px, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(g));
        }
        if alpha < 0.999 {
            scene.fade_from(cell_start, alpha);
        }
    }
    if order.is_empty() && drawer.tile_grid.is_none() {
        let msg = leafy_core::i18n::t("No apps found");
        let px = 14.0 * scale;
        let w = text.measure(msg, crate::fonts::REGULAR, px);
        quads.clear();
        text.layout(msg, crate::fonts::REGULAR, px, g.x + (g.w - w) * 0.5, g.y + 40.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(g));
    }
    // Scrollbar while the list moves.
    if let Some(at) = drawer.scrolled_at {
        let age = now.duration_since(at).as_secs_f32();
        let a = if age < 0.6 { 1.0 } else { (1.0 - (age - 0.6) / 0.3).max(0.0) };
        let max = l.max_scroll();
        if a > 0.0 && max > 0.0 {
            let h = (g.h * g.h / l.content_h).max(48.0 * scale);
            let y = g.y + (g.h - h) * (drawer.scroll / max).clamp(0.0, 1.0);
            scene.push_solid(Rect::new(sheet.right() - 10.0 * scale, y, 4.0 * scale, h), 2.0 * scale, theme.roles.on_surface_variant.with_alpha(0.5 * a));
        }
    }
    if let Some((e, into, tile)) = drawer.cat_progress(now) {
        let origin = tile.map(|t| (t.x + t.w * 0.5, t.y + t.h * 0.5)).unwrap_or((g.x + g.w * 0.5, g.y));
        // In: from the tile's size up; out: the tiles settle from a little
        // larger, as if the category shrank back into its place.
        let k = if into { 0.55 + 0.45 * e } else { 1.06 - 0.06 * e };
        scene.transform_from(content, origin, k, 0.0, 0.0);
        scene.fade_from(content, e.min(1.0));
    }
    if dy.abs() > 0.01 {
        scene.transform_from(start, (0.0, 0.0), 1.0, 0.0, dy);
    }

    // Long-press menu: grouped rows, large outer corners, small inner ones;
    // as wide as its longest label needs (Polish ones are long).
    if let Some(menu) = drawer.menu.as_mut() {
        let px = 14.0 * scale;
        let docked = menu.docked;
        let need = menu.rows.iter().map(|(_, it)| text.measure(it.label_for(docked), crate::fonts::MEDIUM, px)).fold(0.0, f32::max) + 52.0 * scale + 20.0 * scale;
        fit_menu_width(&mut menu.rows, need, (l.sheet.x + 8.0 * scale, l.sheet.right() - 8.0 * scale));
    }
    if let Some(menu) = &drawer.menu {
        paint_menu(menu, None, false, theme, text, quads, scene, scale, now);
    }
}

/// The menu's rows; `at` is the pointer, `up` when it grows upwards.
#[allow(clippy::too_many_arguments)]
pub fn paint_menu(menu: &Menu, at: Option<(f32, f32)>, up: bool, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32, now: Instant) {
    let b = menu.bounds();
    let grow = (now.duration_since(menu.opened).as_secs_f32() / 0.18).min(1.0);
    let ease = 1.0 - (1.0 - grow).powi(3);
    let menu_start = scene.cmds.len();
    // One for all rows, round as the outermost corners are.
    scene.push_shadow_off(b, 3.0 * scale, MENU_OUTER_DP * scale, Color::BLACK.with_alpha(0.2), 10.0 * scale);
    let n = menu.rows.len();
    for (k, (r, item)) in menu.rows.iter().enumerate() {
        let outer = MENU_OUTER_DP * scale;
        let inner = MENU_INNER_DP * scale;
        // A long one stands in columns.
        let top = if k == 0 || menu.rows[k - 1].0.x != r.x { outer } else { inner };
        let bottom = if k + 1 == n || menu.rows[k + 1].0.x != r.x { outer } else { inner };
        let corners = Corners { tl: top, tr: top, br: bottom, bl: bottom };
        scene.push_glass_corners(*r, corners, theme.panel_glass(theme.roles.container_high, 0.96));
        if at.is_some_and(|p| r.contains(p.0, p.1)) {
            scene.push_solid_corners(*r, corners, theme.roles.on_surface.with_alpha(0.12));
        }
        let isz = 20.0 * scale;
        let place = Rect::new(r.x + 16.0 * scale, r.y + (r.h - isz) * 0.5, isz, isz);
        // (The Material subset has no bin: Phosphor's.)
        let draw = if item.is_phosphor() { iconfont::draw_material } else { iconfont::draw_mat };
        draw(scene, text, place, item.icon_for(menu.docked), false, theme.roles.on_surface_variant);
        let px = 14.0 * scale;
        quads.clear();
        text.layout(item.label_for(menu.docked), crate::fonts::MEDIUM, px, r.x + 52.0 * scale, r.y + r.h * 0.5 + px * 0.36, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(*r));
    }
    if ease < 0.999 {
        let origin = (b.x + b.w * 0.5, if up { b.bottom() } else { b.y });
        scene.transform_from(menu_start, origin, 0.9 + 0.1 * ease, 0.0, 0.0);
        scene.fade_from(menu_start, ease);
    }
}

/// The menu of an app's icon on the desktop (right click), by the pointer:
/// above it near the bottom of the screen.
pub fn icon_menu(app: usize, items: &[MenuItem], docked: bool, at: (f32, f32), screen: Rect, text: &TextEngine, scale: f32, now: Instant) -> Menu {
    let need = items.iter().map(|it| text.measure(it.label_for(docked), crate::fonts::MEDIUM, 14.0 * scale)).fold(0.0, f32::max) + 72.0 * scale;
    let (w, row, gap, edge) = (need.max(MENU_W_DP * scale * 0.8), MENU_ROW_DP * scale, MENU_GAP_DP * scale, 8.0 * scale);
    let most = (((screen.h - edge * 2.0 + gap) / (row + gap)) as usize).max(1);
    let per = items.len().div_ceil(items.len().div_ceil(most).max(1)).max(1);
    let all = items.len().div_ceil(per) as f32 * (w + gap) - gap;
    let h = per as f32 * (row + gap) - gap;
    let x = (at.0 - all * 0.5).clamp(screen.x + edge, (screen.right() - edge - all).max(screen.x + edge));
    let y = if at.1 + edge + h > screen.bottom() - edge { at.1 - edge - h } else { at.1 + edge }.max(screen.y + edge);
    let rows = items.iter().enumerate().map(|(i, it)| (Rect::new(x + (i / per) as f32 * (w + gap), y + (i % per) as f32 * (row + gap), w, row), *it)).collect();
    Menu { app, rows, opened: now, docked }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(count: usize) -> Drawer {
        let mut d = Drawer::default();
        d.layout = Some(layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 24.0, 868.0, 1.0, count, GridLook::default(), DrawerSearch::Top));
        d.order = (0..count).collect();
        d
    }

    #[test]
    fn the_sheet_follows_launcher3_on_a_tablet() {
        let l = layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 24.0, 868.0, 1.0, 40, GridLook::default(), DrawerSearch::Top);
        assert_eq!(l.cols, 6);
        assert_eq!(l.handle.w, 32.0);
        assert_eq!(l.handle.h, 4.0);
        assert_eq!(l.search.h, 48.0);
        assert!((l.sheet.w - (6.0 * 120.0 + 48.0)).abs() < 0.5);
        assert!((l.sheet.x + l.sheet.w * 0.5 - 800.0).abs() < 0.5, "centred");
        assert_eq!(l.sheet.bottom(), 900.0, "a bottom sheet");
        assert_eq!(l.rows, 7);
        // A narrow screen keeps at least three columns inside its margins.
        let p = layout(Rect::new(0.0, 0.0, 400.0, 900.0), 24.0, 868.0, 1.0, 40, GridLook::default(), DrawerSearch::Top);
        assert!(p.cols >= 3 && p.sheet.w <= 400.0 - 64.0 + 0.5);
    }

    #[test]
    fn a_tap_launches_the_app_under_the_finger() {
        let mut d = open(20);
        let l = d.layout.unwrap();
        let c = l.cell(7, 0.0);
        let now = Instant::now();
        assert_eq!(d.press(c.x + 20.0, c.y + 30.0, now), DrawerEvent::None);
        assert_eq!(d.release(c.x + 22.0, c.y + 31.0, now + Duration::from_millis(90), 1.0), DrawerEvent::Launch(7));
    }

    #[test]
    fn dragging_scrolls_and_a_fling_keeps_going_then_stops() {
        let mut d = open(200);
        let l = d.layout.unwrap();
        let t0 = Instant::now();
        let (x, y) = (l.grid.x + 50.0, l.grid.y + 500.0);
        d.press(x, y, t0);
        for k in 1..=10 {
            d.motion(x, y - k as f32 * 30.0, t0 + Duration::from_millis(k * 10), 1.0);
        }
        assert!((d.scroll - 300.0).abs() < 1.0, "{}", d.scroll);
        assert_eq!(d.release(x, y - 300.0, t0 + Duration::from_millis(105), 1.0), DrawerEvent::None);
        assert!(d.velocity > 1000.0, "flung: {}", d.velocity);
        let mut now = t0 + Duration::from_millis(105);
        for _ in 0..240 {
            now += Duration::from_millis(16);
            d.tick(now, 0.016, 1.0);
        }
        assert!(d.scroll > 600.0 && d.velocity == 0.0, "{} {}", d.scroll, d.velocity);
        assert!(d.scroll <= l.max_scroll() + 0.01 || d.scroll <= open(200).layout.unwrap().max_scroll());
    }

    #[test]
    fn pulled_down_from_the_top_it_closes_and_a_small_pull_springs_back() {
        let mut d = open(40);
        let l = d.layout.unwrap();
        let t0 = Instant::now();
        let (x, y) = (l.grid.x + 50.0, l.grid.y + 40.0);
        d.press(x, y, t0);
        d.motion(x, y + 60.0, t0 + Duration::from_millis(200), 1.0);
        assert!(d.pull > 40.0, "the sheet moves with the finger: {}", d.pull);
        // Held still, then let go: springs back.
        assert_eq!(d.release(x, y + 60.0, t0 + Duration::from_millis(500), 1.0), DrawerEvent::None);
        let mut now = t0 + Duration::from_millis(500);
        for _ in 0..60 {
            now += Duration::from_millis(16);
            d.tick(now, 0.016, 1.0);
        }
        assert_eq!(d.pull, 0.0);
        // A long pull closes.
        d.press(x, y, now);
        d.motion(x, y + 300.0, now + Duration::from_millis(400), 1.0);
        assert_eq!(d.release(x, y + 300.0, now + Duration::from_millis(900), 1.0), DrawerEvent::Close);
        // So does a quick flick down from the handle.
        let mut d = open(40);
        let h = d.layout.unwrap().handle;
        d.press(h.x, h.y, now);
        d.motion(h.x, h.y + 20.0, now + Duration::from_millis(10), 1.0);
        d.motion(h.x, h.y + 50.0, now + Duration::from_millis(20), 1.0);
        assert_eq!(d.release(h.x, h.y + 50.0, now + Duration::from_millis(25), 1.0), DrawerEvent::Close);
        // A tap on the scrim above the sheet closes at once.
        let mut d = open(40);
        assert_eq!(d.press(800.0, 10.0, now), DrawerEvent::Close);
    }

    #[test]
    fn a_long_press_opens_the_menu_and_a_row_acts_on_the_app() {
        let mut d = open(20);
        let l = d.layout.unwrap();
        let c = l.cell(3, 0.0);
        let t0 = Instant::now();
        d.press(c.x + 40.0, c.y + 30.0, t0);
        assert!(!d.tick(t0 + Duration::from_millis(200), 0.016, 1.0));
        assert!(d.tick(t0 + Duration::from_millis(420), 0.016, 1.0), "menu after 400 ms");
        assert_eq!(d.release(c.x + 40.0, c.y + 30.0, t0 + Duration::from_millis(600), 1.0), DrawerEvent::None, "lifting does not launch");
        let menu = d.menu.clone().expect("menu");
        assert_eq!(menu.app, 3);
        let b = menu.bounds();
        assert!(b.y >= c.y + 8.0 + ICON_DP, "below the icon: {b:?}");
        assert!(l.sheet.x <= b.x && b.right() <= l.sheet.right());
        let split = menu.rows.iter().find(|r| r.1 == MenuItem::Split).unwrap().0;
        assert_eq!(d.press(split.x + 10.0, split.y + 10.0, t0 + Duration::from_secs(1)), DrawerEvent::Item(MenuItem::Split, 3));
        assert!(d.menu.is_none());
        // A press elsewhere only closes the menu.
        d.press(c.x + 40.0, c.y + 30.0, t0);
        d.tick(t0 + Duration::from_millis(450), 0.016, 1.0);
        d.release(c.x + 40.0, c.y + 30.0, t0 + Duration::from_millis(500), 1.0);
        assert_eq!(d.press(l.grid.x + 5.0, l.grid.bottom() - 5.0, t0 + Duration::from_secs(1)), DrawerEvent::None);
        assert!(d.menu.is_none());
        assert_eq!(d.release(l.grid.x + 5.0, l.grid.bottom() - 5.0, t0 + Duration::from_millis(1050), 1.0), DrawerEvent::None);
    }

    #[test]
    fn categories_show_tiles_and_the_cluster_opens_the_category() {
        let l = layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 24.0, 868.0, 1.0, 40, GridLook::default(), DrawerSearch::Top);
        let g = tile_grid(&l, 1.0);
        assert_eq!(g.cols, 4, "four tiles across the tablet sheet");
        assert!(g.tile > 150.0);
        let mut d = Drawer { layout: Some(l), tile_grid: Some(g), ..Default::default() };
        d.tiles = vec![(0, (0..9).collect()), (2, vec![20, 21])];
        let now = Instant::now();
        // A big icon launches.
        let t0 = g.tile(&l, 0, 0.0);
        let s1 = g.slot(t0, 1);
        d.press(s1.x + 5.0, s1.y + 5.0, now);
        assert_eq!(d.release(s1.x + 5.0, s1.y + 5.0, now + Duration::from_millis(80), 1.0), DrawerEvent::Launch(1));
        // The cluster opens the category.
        let s3 = g.slot(t0, 3);
        d.press(s3.x + 5.0, s3.y + 5.0, now);
        assert_eq!(d.release(s3.x + 5.0, s3.y + 5.0, now + Duration::from_millis(80), 1.0), DrawerEvent::None);
        assert_eq!(d.category, Some(0));
        // A tile with four apps or fewer has no cluster: all big icons.
        let t1 = g.tile(&l, 1, 0.0);
        let s = g.slot(t1, 1);
        d.tile_grid = Some(g);
        d.press(s.x + 5.0, s.y + 5.0, now);
        assert_eq!(d.release(s.x + 5.0, s.y + 5.0, now + Duration::from_millis(80), 1.0), DrawerEvent::Launch(21));
        // Back from the category with the header button.
        let b = back_rect(&l);
        d.press(b.x + 5.0, b.y + 5.0, now);
        assert_eq!(d.category, None);
    }

    #[test]
    fn near_the_bottom_the_menu_opens_above_the_icon() {
        let l = layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 24.0, 868.0, 1.0, 40, GridLook::default(), DrawerSearch::Top);
        let cell = Rect::new(l.grid.x, l.grid.bottom() - 100.0, l.cell_w, l.cell_h);
        let rows = menu_rows(cell, &l, 1.0);
        assert!(rows.last().unwrap().0.bottom() <= cell.y, "{rows:?}");
    }
}
