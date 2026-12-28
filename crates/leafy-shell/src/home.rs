//! Tablet home screen: app icons on the wallpaper (Launcher3's workspace).
//!
//! The icons sit on a grid and are kept in `~/.config/leafyui/home` (one
//! `desktop-id col row` per line). Holding an icon starts editing: every
//! icon floats on its own phase, can be dragged to another cell (the one
//! there swaps) or removed with its badge; a tap on the wallpaper ends it.
//! Holding the wallpaper opens a small menu (wallpaper and style, home
//! settings, edit, widgets). The dock is the taskbar, kept up while home
//! shows. Widgets (`homewidgets`) take a block of cells, saved as
//! `widget:<kind> col row`, and move like icons. An icon dropped on another
//! makes a folder (`homefolders`), which can take a block of cells too. While
//! editing, a bar at the bottom changes the grid.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use leafy_core::{theme::Theme, Color};
use leafy_render::{
    scene::{Corners, Scene},
    text::{TextEngine, TextQuad},
    Rect,
};

use crate::homefolders::{self, Folder, Panel, Pen, Slot, Style};
use crate::{apps::AppIndex, iconcache::IconCache, iconfont};

/// Launcher3 workspace icon on a tablet, dp.
pub const ICON_DP: f32 = 60.0;
/// How long a still finger waits before an icon lifts (or the menu opens).
pub const LONG_PRESS: Duration = Duration::from_millis(450);
const SLOP_DP: f32 = 10.0;
const CELL_W_DP: f32 = 112.0;
const CELL_H_DP: f32 = 116.0;
const LABEL_PX: f32 = 13.0;
const BADGE_DP: f32 = 22.0;
const MENU_W_DP: f32 = 250.0;
const MENU_ROW_DP: f32 = 52.0;
const MENU_GAP_DP: f32 = 2.0;
const MENU_OUTER_DP: f32 = 22.0;
const MENU_INNER_DP: f32 = 4.0;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item {
    /// The app's desktop id (`AppEntry::id`), or `widget:<kind>`.
    pub id: String,
    pub col: u8,
    pub row: u8,
    /// A widget's size in cells (0: its default).
    pub w: u8,
    pub h: u8,
    pub folder: Option<Folder>,
}

/// A widget edge being dragged to resize it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug)]
pub struct Resize {
    pub idx: usize,
    pub edge: Edge,
    pub x: f32,
    pub y: f32,
    /// Column, row, width and height when the finger went down.
    pub from: (u8, u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub grid: Rect,
    pub cols: u8,
    pub rows: u8,
    pub cell_w: f32,
    pub cell_h: f32,
    /// Icon size, dp, and the room its name takes.
    pub icon: f32,
    pub label: f32,
}

impl Layout {
    pub fn cell(&self, col: u8, row: u8) -> Rect {
        Rect::new(self.grid.x + col as f32 * self.cell_w, self.grid.y + row as f32 * self.cell_h, self.cell_w, self.cell_h)
    }

    pub fn cell_at(&self, x: f32, y: f32) -> Option<(u8, u8)> {
        if !self.grid.contains(x, y) {
            return None;
        }
        let c = ((x - self.grid.x) / self.cell_w).floor() as i32;
        let r = ((y - self.grid.y) / self.cell_h).floor() as i32;
        (c >= 0 && r >= 0 && c < self.cols as i32 && r < self.rows as i32).then_some((c as u8, r as u8))
    }

    /// Where an icon is drawn in its cell (label under it).
    pub fn icon_rect(&self, cell: Rect, scale: f32) -> Rect {
        let label = self.label * scale;
        let d = (self.icon * scale).min(cell.w - 8.0 * scale).min(cell.h - label - 6.0 * scale).max(16.0 * scale);
        Rect::new(cell.x + (cell.w - d) * 0.5, cell.y + (cell.h - d - label) * 0.5, d, d)
    }
}

/// The grid between the status bar and the dock.
pub fn layout_for(screen: Rect, scale: f32, look: leafy_core::config::GridLook) -> Layout {
    let top = screen.y + 56.0 * scale;
    // Handle strip + the taskbar standing over it + a little air.
    let bottom = screen.bottom() - 32.0 * scale - (crate::taskbar::BOTTOM_MARGIN_DP + crate::taskbar::height(look.dock)) * scale - 20.0 * scale;
    let side = 28.0 * scale;
    let area = Rect::new(screen.x + side, top, (screen.w - side * 2.0).max(1.0), (bottom - top).max(1.0));
    // Without names the icons take their room, as iOS' large ones.
    let (label, icon) = if look.labels { (26.0, ICON_DP * look.icon) } else { (0.0, (ICON_DP + 24.0) * look.icon) };
    // Bigger icons take bigger cells, smaller ones do not crowd.
    let more = ICON_DP * (look.icon - 1.0);
    let want_w = (CELL_W_DP + more.max(0.0)) * scale;
    let want_h = (CELL_H_DP + more).max(72.0) * scale;
    let cols = if look.cols > 0 { look.cols } else { ((area.w / want_w).floor() as u8).clamp(4, 8) };
    let rows = if look.rows > 0 { look.rows } else { ((area.h / want_h).floor() as u8).clamp(3, 7) };
    let cell_w = area.w / cols as f32;
    // Rows that were asked for spread over the screen.
    let cell_h = if look.rows > 0 { area.h / rows as f32 } else { want_h.min(area.h / rows as f32) };
    Layout { grid: Rect::new(area.x, area.y, area.w, cell_h * rows as f32), cols, rows, cell_w, cell_h, icon, label }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Widgets,
    Wallpaper,
    HomeSettings,
    Edit,
}

impl MenuAction {
    pub const ALL: [MenuAction; 4] = [MenuAction::Widgets, MenuAction::Wallpaper, MenuAction::HomeSettings, MenuAction::Edit];

    pub fn label(self) -> &'static str {
        match self {
            MenuAction::Widgets => leafy_core::i18n::t("Widgets"),
            MenuAction::Wallpaper => leafy_core::i18n::t("Wallpaper & style"),
            MenuAction::HomeSettings => leafy_core::i18n::t("Home settings"),
            MenuAction::Edit => leafy_core::i18n::t("Edit Home screen"),
        }
    }

    fn glyph(self) -> char {
        match self {
            MenuAction::Widgets => iconfont::glyph::SQUARES,
            MenuAction::Wallpaper => iconfont::glyph::PALETTE,
            MenuAction::HomeSettings => iconfont::glyph::GEAR,
            MenuAction::Edit => iconfont::glyph::PENCIL,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub rows: Vec<(Rect, MenuAction)>,
    pub opened: Instant,
}

impl Menu {
    pub fn bounds(&self) -> Rect {
        let first = self.rows.first().map(|r| r.0).unwrap_or_default();
        let last = self.rows.last().map(|r| r.0).unwrap_or_default();
        Rect::new(first.x, first.y, first.w, last.bottom() - first.y)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Press {
    pub x: f32,
    pub y: f32,
    pub at: Instant,
    pub item: Option<usize>,
    pub moved: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub idx: usize,
    pub x: f32,
    pub y: f32,
    /// Finger to the icon's centre.
    pub ox: f32,
    pub oy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    None,
    /// A tap on nothing.
    Tap,
    Launch(String),
    Menu(MenuAction),
    /// More or fewer columns, rows.
    Grid(i32, i32),
    /// A folder's name is typed: the keyboard comes up, or goes.
    Typing(bool),
    /// A tap on a widget's control (player buttons, the search bar).
    Widget(crate::homewidgets::Hit),
}

/// The widget picker: a sheet from the bottom with a preview per widget.
#[derive(Clone, Debug)]
pub struct Picker {
    pub opened: Instant,
    pub sheet: Rect,
    pub cards: Vec<(Rect, crate::homewidgets::Kind)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Cols(i32),
    Rows(i32),
    Widgets,
    Done,
}

#[derive(Debug, Default)]
pub struct Home {
    pub items: Vec<Item>,
    pub editing: bool,
    pub edit_t: f32,
    /// Shown on screen (fades out as an app comes up).
    pub shown_t: f32,
    /// `[theme] home_locked`: nothing is moved.
    pub locked: bool,
    pub phase: f32,
    pub press: Option<Press>,
    pub drag: Option<Drag>,
    pub menu: Option<Menu>,
    pub picker: Option<Picker>,
    /// The widget with the resize frame (edit mode).
    pub selected: Option<usize>,
    pub resize: Option<Resize>,
    /// The folder that is open (or closing), by id.
    pub folder: Option<String>,
    pub folder_open: bool,
    folder_t: f32,
    /// The finger is on this app of it.
    in_folder: Option<usize>,
    /// Its name while typed.
    pub naming: Option<String>,
    /// The bar shown while editing.
    tools: Vec<(Rect, Tool)>,
    pub layout: Option<Layout>,
    loaded: bool,
    /// The layout as saved: `items` is it fitted to the current grid, so a
    /// smaller grid (rotation, a first frame before the output size is
    /// known) never loses where things were.
    saved: Vec<Item>,
    /// Where each icon is drawn, gliding to its cell (top-left of the cell).
    /// Where each item is drawn (x, y, w, h), easing to its cells: icons
    /// glide after a drop or swap, widgets also grow and shrink.
    glide: HashMap<String, (f32, f32, f32, f32)>,
}

pub fn path() -> std::path::PathBuf {
    leafy_core::paths::config_dir().join("home")
}

pub fn parse(s: &str) -> Vec<Item> {
    s.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let id = it.next()?.to_string();
            let col = it.next()?.parse().ok()?;
            let row = it.next()?.parse().ok()?;
            let w = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let h = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let folder = id.starts_with(FOLDER).then(|| Folder {
                style: Style::parse(it.next().unwrap_or("")),
                apps: it.next().unwrap_or("").split('|').filter(|a| !a.is_empty()).map(str::to_string).collect(),
                name: it.by_ref().collect::<Vec<_>>().join(" "),
            });
            if folder.as_ref().is_some_and(|f| f.apps.is_empty()) {
                return None;
            }
            Some(Item { id, col, row, w, h, folder })
        })
        .collect()
}

pub fn serialize(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| if let Some(f) = &i.folder { format!("{} {} {} {} {} {} {} {}\n", i.id, i.col, i.row, i.w, i.h, f.style.id(), f.apps.join("|"), f.name) } else if i.w > 0 || i.h > 0 { format!("{} {} {} {} {}\n", i.id, i.col, i.row, i.w, i.h) } else { format!("{} {} {}\n", i.id, i.col, i.row) })
        .collect()
}

impl Home {
    pub fn is_active(&self) -> bool {
        self.press.is_some() || self.drag.is_some() || self.menu.is_some() || self.picker.is_some() || self.resize.is_some() || self.folder_open
    }

    /// Something opened over it: let go of everything.
    pub fn leave(&mut self) {
        (self.press, self.drag, self.resize) = (None, None, None);
        (self.menu, self.picker) = (None, None);
        if self.folder_open {
            self.close_folder();
        }
    }

    pub fn is_moving(&self) -> bool {
        self.editing
            || (self.edit_t > 0.001 && self.edit_t < 0.999)
            || (self.shown_t > 0.001 && self.shown_t < 0.999)
            || self.drag.is_some()
            || self.resize.is_some()
            || (self.folder_t > 0.001 && self.folder_t < 0.999)
            || self.press.is_some_and(|p| !p.moved)
            || self.menu.as_ref().is_some_and(|m| m.opened.elapsed() < Duration::from_millis(250))
            || self.picker.as_ref().is_some_and(|p| p.opened.elapsed() < Duration::from_millis(400))
    }

    /// Read the saved icons once (the first few apps when there is none).
    pub fn ensure_loaded(&mut self, apps: &AppIndex) {
        if self.loaded || apps.entries.is_empty() {
            return;
        }
        self.loaded = true;
        if let Ok(s) = std::fs::read_to_string(path()).map_err(|_| ()).and_then(|s| if cfg!(test) { Err(()) } else { Ok(s) }) {
            self.items = parse(&s);
            self.saved = self.items.clone();
            return;
        }
        // A fresh home: the everyday apps, if installed, along the top row.
        const FIRST: [&str; 8] = ["files", "nautilus", "firefox", "chrom", "terminal", "kitty", "settings", "notes"];
        let mut picked: Vec<String> = Vec::new();
        for key in FIRST {
            if let Some(e) = apps.shown().map(|e| e.1).find(|e| e.id.to_lowercase().contains(key) && !picked.contains(&e.id)) {
                picked.push(e.id.clone());
            }
        }
        for (_, e) in apps.shown() {
            if picked.len() >= 6 {
                break;
            }
            if !picked.contains(&e.id) {
                picked.push(e.id.clone());
            }
        }
        self.items = picked.into_iter().take(6).enumerate().map(|(i, id)| Item { id, col: i as u8, row: 0, ..Default::default() }).collect();
        self.saved = self.items.clone();
    }

    pub fn save(&mut self) {
        // What is on the grid now is the layout; an item parked off a small
        // grid keeps the place it had.
        let old = std::mem::take(&mut self.saved);
        self.saved = self
            .items
            .iter()
            .map(|it| if it.col >= PARKED { old.iter().find(|o| o.id == it.id).cloned().unwrap_or_else(|| it.clone()) } else { it.clone() })
            .collect();
        // Tests never touch the user's real home layout.
        if cfg!(test) {
            return;
        }
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serialize(&self.saved));
    }

    fn occupied(&self, col: u8, row: u8) -> Option<usize> {
        self.items.iter().position(|i| covers(i, col, row))
    }

    /// `w`×`h` cells at (`col`, `row`) are on the grid and empty (but for
    /// `except`).
    fn area_free(&self, l: &Layout, col: u8, row: u8, w: u8, h: u8, except: Option<usize>) -> bool {
        if col as u16 + w as u16 > l.cols as u16 || row as u16 + h as u16 > l.rows as u16 {
            return false;
        }
        (col..col + w).all(|c| (row..row + h).all(|r| self.occupied(c, r).is_none_or(|j| Some(j) == except)))
    }

    fn find_free(&self, l: &Layout, w: u8, h: u8, except: Option<usize>) -> Option<(u8, u8)> {
        (0..l.rows).flat_map(|r| (0..l.cols).map(move |c| (c, r))).find(|&(c, r)| self.area_free(l, c, r, w, h, except))
    }

    /// Of a widget here, in pixels of density one.
    pub fn widget_size(&self, it: &Item) -> (f32, f32) {
        let (w, h) = span(it);
        (w as f32 * CELL_W_DP, h as f32 * CELL_H_DP)
    }

    /// Put a widget on the first block of cells it fits (once each).
    pub fn add_widget(&mut self, kind: crate::homewidgets::Kind) -> bool {
        if self.items.iter().any(|i| i.id == kind.id()) {
            return false;
        }
        let Some(l) = self.layout else { return false };
        let (w, h) = kind.size();
        let Some((col, row)) = self.find_free(&l, w, h, None) else { return false };
        self.items.push(Item { id: kind.id().to_string(), col, row, ..Default::default() });
        self.save();
        true
    }

    /// The cells an item takes, as one rectangle.
    pub fn item_rect(l: &Layout, it: &Item) -> Rect {
        let (w, h) = span(it);
        let c = l.cell(it.col, it.row);
        Rect::new(c.x, c.y, c.w * w as f32, c.h * h as f32)
    }

    /// The resize handles of a widget: touch areas at its edges' middles.
    pub fn handles(l: &Layout, it: &Item, scale: f32) -> [(Rect, Edge); 4] {
        handle_rects(inset(Self::item_rect(l, it), scale), scale)
    }

    /// The new block for a resize with the finger at (`x`, `y`), snapped to
    /// cells and kept in the widget's size range and on the grid.
    fn resized(l: &Layout, rz: &Resize, limits: Limits, x: f32, y: f32) -> (u8, u8, u8, u8) {
        let (c0, r0, w0, h0) = (rz.from.0 as i32, rz.from.1 as i32, rz.from.2 as i32, rz.from.3 as i32);
        let (_, (mnw, mnh), (mxw, mxh)) = limits;
        let dc = ((x - rz.x) / l.cell_w).round() as i32;
        let dr = ((y - rz.y) / l.cell_h).round() as i32;
        let (mut c, mut r, mut w, mut h) = (c0, r0, w0, h0);
        match rz.edge {
            Edge::Right => w = (w0 + dc).clamp(mnw as i32, (mxw as i32).min(l.cols as i32 - c0).max(mnw as i32)),
            Edge::Left => {
                w = (w0 - dc).clamp(mnw as i32, (mxw as i32).min(c0 + w0).max(mnw as i32));
                c = c0 + w0 - w;
            }
            Edge::Bottom => h = (h0 + dr).clamp(mnh as i32, (mxh as i32).min(l.rows as i32 - r0).max(mnh as i32)),
            Edge::Top => {
                h = (h0 - dr).clamp(mnh as i32, (mxh as i32).min(r0 + h0).max(mnh as i32));
                r = r0 + h0 - h;
            }
        }
        (c.max(0) as u8, r.max(0) as u8, w as u8, h as u8)
    }

    /// Where an item is held from: an icon's centre, a widget's middle.
    fn grab_center(l: &Layout, it: &Item, scale: f32) -> (f32, f32) {
        let r = if limits(it).is_some() { Self::item_rect(l, it) } else { l.icon_rect(l.cell(it.col, it.row), scale) };
        (r.x + r.w * 0.5, r.y + r.h * 0.5)
    }

    /// Put an app on the first free cell (nothing when it is already there).
    pub fn add(&mut self, id: &str) -> bool {
        if self.items.iter().any(|i| i.id == id || i.folder.as_ref().is_some_and(|f| f.apps.iter().any(|a| a == id))) {
            return false;
        }
        let Some(l) = self.layout else { return false };
        for row in 0..l.rows {
            for col in 0..l.cols {
                if self.occupied(col, row).is_none() {
                    self.items.push(Item { id: id.to_string(), col, row, ..Default::default() });
                    return true;
                }
            }
        }
        false
    }

    /// The saved layout on this grid: what fits stays where it was, what
    /// does not goes to the first free place, and what finds none is parked
    /// off the grid (not drawn) until the grid is big enough again.
    fn fit(&mut self, l: &Layout) {
        if self.saved.is_empty() && !self.items.is_empty() {
            self.saved = self.items.clone();
        }
        self.items = self.saved.clone();
        let mut lost = Vec::new();
        for i in 0..self.items.len() {
            let (w, h) = span(&self.items[i]);
            let (c, r) = (self.items[i].col, self.items[i].row);
            self.items[i].col = PARKED;
            if self.area_free(l, c, r, w, h, Some(i)) {
                self.items[i].col = c;
            } else {
                lost.push(i);
            }
        }
        for i in lost {
            // A widget wider or taller than this grid shrinks to it.
            if let Some((_, (mw, mh), _)) = limits(&self.items[i]) {
                let (w, h) = span(&self.items[i]);
                if w > l.cols && l.cols >= mw {
                    self.items[i].w = l.cols;
                    self.items[i].h = h;
                }
                if h > l.rows && l.rows >= mh {
                    self.items[i].w = span(&self.items[i]).0;
                    self.items[i].h = l.rows;
                }
            }
            let (w, h) = span(&self.items[i]);
            if let Some((col, row)) = self.find_free(l, w, h, Some(i)) {
                self.items[i].col = col;
                self.items[i].row = row;
            }
        }
    }

    fn item_at(&self, l: &Layout, x: f32, y: f32) -> Option<usize> {
        let (c, r) = l.cell_at(x, y)?;
        self.occupied(c, r)
    }

    fn badge(l: &Layout, item: &Item, scale: f32) -> Rect {
        let d = BADGE_DP * scale;
        if let Some(f) = &item.folder {
            // On the tile's round corner.
            let r = tile(l, item, scale);
            let k = homefolders::radius(r, f.style) * 0.29;
            return Rect::new(r.x + k - d * 0.5, r.y + k - d * 0.5, d, d);
        }
        if widget(item).is_some() {
            let r = Self::item_rect(l, item);
            return Rect::new(r.x + 4.0 * scale, r.y + 4.0 * scale, d, d);
        }
        let icon = l.icon_rect(l.cell(item.col, item.row), scale);
        Rect::new(icon.x - d * 0.3, icon.y - d * 0.3, d, d)
    }

    /// A finger (or button) down on the home screen.
    pub fn press(&mut self, x: f32, y: f32, now: Instant, scale: f32) {
        let Some(l) = self.layout else { return };
        if let Some(p) = self.picker.take() {
            // A card adds its widget (and edit mode, to place it); a tap
            // outside the sheet closes it.
            if let Some((_, k)) = p.cards.iter().find(|(r, _)| r.contains(x, y)) {
                if self.add_widget(*k) {
                    self.editing = true;
                }
            } else if p.sheet.contains(x, y) {
                self.picker = Some(p);
            }
            self.press = None;
            return;
        }
        if let Some(menu) = &self.menu {
            if menu.rows.iter().any(|(r, _)| r.contains(x, y)) {
                // Acts on release.
                self.press = Some(Press { x, y, at: now, item: None, moved: true });
                return;
            }
            self.menu = None;
            self.press = None;
            return;
        }
        if self.folder_open {
            self.press_folder(&l, x, y, now, scale);
            return;
        }
        if self.editing {
            if self.tools.iter().any(|(r, _)| r.contains(x, y)) {
                // Acts on release.
                self.press = Some(Press { x, y, at: now, item: None, moved: true });
                return;
            }
            if let Some(i) = self.selected.filter(|&i| i < self.items.len()) {
                if let Some((_, edge)) = Self::handles(&l, &self.items[i], scale).into_iter().find(|(r, _)| r.contains(x, y)) {
                    let it = &self.items[i];
                    let (w, h) = span(it);
                    self.resize = Some(Resize { idx: i, edge, x, y, from: (it.col, it.row, w, h) });
                    self.press = None;
                    return;
                }
            }
            let d = BADGE_DP * scale * 0.25;
            if let Some(i) = self.items.iter().position(|it| {
                let b = Self::badge(&l, it, scale);
                Rect::new(b.x - d, b.y - d, b.w + d * 2.0, b.h + d * 2.0).contains(x, y)
            }) {
                self.items.remove(i);
                self.selected = None;
                self.save();
                self.press = None;
                return;
            }
        }
        self.press = Some(Press { x, y, at: now, item: self.item_at(&l, x, y), moved: false });
    }

    /// The open folder's place in `items`.
    fn folder_at(&self) -> Option<usize> {
        let id = self.folder.as_ref()?;
        self.items.iter().position(|i| i.id == *id)
    }

    fn panel(&self, l: &Layout, scale: f32) -> Option<(usize, Panel)> {
        let i = self.folder_at()?;
        Some((i, Panel::at(l.grid, self.items[i].folder.as_ref()?.apps.len(), scale, self.naming.is_some(), self.editing)))
    }

    fn open_folder(&mut self, i: usize) {
        self.folder = Some(self.items[i].id.clone());
        self.folder_open = true;
    }

    /// Escape, a tap beside it, or home left.
    pub fn close_folder(&mut self) {
        self.end_naming();
        self.folder_open = false;
        self.in_folder = None;
    }

    fn end_naming(&mut self) {
        let Some(name) = self.naming.take() else { return };
        if let Some(f) = self.folder_at().and_then(|i| self.items[i].folder.as_mut()) {
            f.name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            self.save();
        }
    }

    /// Typing a folder's name, and Escape. `true`: the key was for us.
    pub fn key(&mut self, keysym: u32, typed: Option<char>) -> bool {
        if !self.folder_open {
            return false;
        }
        match (keysym, self.naming.as_mut()) {
            (0xff1b, None) => self.close_folder(),
            (0xff1b, _) => self.naming = None,
            (0xff0d | 0xff8d, _) => self.end_naming(),
            (0xff08, Some(d)) => drop(d.pop()),
            (_, Some(d)) => d.extend(typed.filter(|c| !c.is_control() && d.chars().count() < 40)),
            _ => return false,
        }
        true
    }

    fn press_folder(&mut self, l: &Layout, x: f32, y: f32, now: Instant, scale: f32) {
        let Some((i, p)) = self.panel(l, scale) else {
            self.folder_open = false;
            return;
        };
        self.press = Some(Press { x, y, at: now, item: None, moved: true });
        if p.name.contains(x, y) && self.editing {
            if self.naming.is_none() {
                self.naming = self.items[i].folder.as_ref().map(|f| f.name.clone());
            }
            return;
        }
        self.end_naming();
        if !p.rect.contains(x, y) {
            self.close_folder();
        } else if let Some(k) = p.apps.iter().position(|r| r.contains(x, y)) {
            self.in_folder = Some(k);
            self.press = Some(Press { x, y, at: now, item: None, moved: false });
        } else if let Some((_, v)) = p.styles.iter().find(|(r, _)| r.contains(x, y)) {
            self.items[i].folder.as_mut().into_iter().for_each(|f| f.style = *v);
            self.save();
        } else if let Some((_, (w, h))) = p.sizes.iter().find(|(r, _)| r.contains(x, y)) {
            // Here when there is room, else where there is some.
            let (c, r) = (self.items[i].col, self.items[i].row);
            let at = if self.area_free(l, c, r, *w, *h, Some(i)) { Some((c, r)) } else { self.find_free(l, *w, *h, Some(i)) };
            if let Some((c, r)) = at {
                let it = &mut self.items[i];
                (it.col, it.row, it.w, it.h) = (c, r, *w, *h);
                self.save();
            }
        }
    }

    /// An app held in the open folder goes out with the finger.
    fn take_out(&mut self, l: &Layout, k: usize, p: Press) {
        let Some(i) = self.folder_at() else { return };
        // A place of its own first: with none it stays.
        let Some((col, row)) = self.find_free(l, 1, 1, None) else { return };
        let Some(f) = self.items[i].folder.as_mut().filter(|f| k < f.apps.len()) else { return };
        let id = f.apps.remove(k);
        // The last one left needs no folder.
        if f.apps.len() == 1 {
            let id = f.apps.remove(0);
            self.items[i] = Item { id, col: self.items[i].col, row: self.items[i].row, ..Default::default() };
        }
        self.items.push(Item { id, col, row, ..Default::default() });
        self.close_folder();
        self.editing = true;
        self.drag = Some(Drag { idx: self.items.len() - 1, x: p.x, y: p.y, ox: 0.0, oy: 0.0 });
        self.save();
    }

    /// What an icon let go with its middle at (`x`, `y`) joins: a folder, or
    /// an app right under it.
    fn joins(&self, l: &Layout, idx: usize, x: f32, y: f32, scale: f32) -> Option<usize> {
        self.items.iter().enumerate().position(|(j, it)| {
            if j == idx || it.col >= PARKED || widget(it).is_some() {
                return false;
            }
            let r = tile(l, it, scale);
            if it.folder.is_some() { r.contains(x, y) } else { (r.x + r.w * 0.5 - x).hypot(r.y + r.h * 0.5 - y) < r.w * 0.32 }
        })
    }

    fn join(&mut self, idx: usize, j: usize) {
        let id = self.items[idx].id.clone();
        match self.items[j].folder.as_mut() {
            Some(f) => f.apps.push(id),
            None => {
                let n = (1..).find(|n| !self.items.iter().any(|i| i.id == format!("{FOLDER}{n}"))).unwrap_or(1);
                let first = std::mem::replace(&mut self.items[j].id, format!("{FOLDER}{n}"));
                self.items[j].folder = Some(Folder { name: leafy_core::i18n::t("Folder").into(), style: Style::Grid, apps: vec![first, id] });
            }
        }
        self.items.remove(idx);
        self.selected = None;
        self.save();
    }

    /// The finger moved: `true` when home keeps it (an icon is carried).
    pub fn motion(&mut self, x: f32, y: f32, scale: f32) -> bool {
        if let (Some(rz), Some(l)) = (self.resize, self.layout) {
            if let Some(k) = self.items.get(rz.idx).and_then(limits) {
                let (c, r, w, h) = Self::resized(&l, &rz, k, x, y);
                let it = &self.items[rz.idx];
                if (c, r, w, h) != (it.col, it.row, span(it).0, span(it).1) && self.area_free(&l, c, r, w, h, Some(rz.idx)) {
                    let it = &mut self.items[rz.idx];
                    (it.col, it.row, it.w, it.h) = (c, r, w, h);
                }
            }
            return true;
        }
        if let Some(d) = self.drag.as_mut() {
            d.x = x;
            d.y = y;
            return true;
        }
        if self.folder_open {
            if self.press.is_some_and(|p| (x - p.x).hypot(y - p.y) > SLOP_DP * scale) {
                self.in_folder = None;
            }
            return true;
        }
        let Some(p) = self.press.as_mut() else { return false };
        if !p.moved && (x - p.x).hypot(y - p.y) > SLOP_DP * scale {
            p.moved = true;
            // Editing: an icon goes with the finger at once.
            if self.editing {
                if let (Some(idx), Some(l)) = (p.item, self.layout) {
                    let (cx, cy) = Self::grab_center(&l, &self.items[idx], scale);
                    let (ox, oy) = (cx - p.x, cy - p.y);
                    self.drag = Some(Drag { idx, x, y, ox, oy });
                    self.press = None;
                    return true;
                }
            }
        }
        self.editing
    }

    /// Long presses and the edit-mode float. `true` while moving.
    pub fn tick(&mut self, now: Instant, dt: f32, visible: bool, animations: bool, scale: f32) -> bool {
        if let Some(p) = self.press {
            if !p.moved && now.saturating_duration_since(p.at) >= LONG_PRESS {
                self.press = None;
                match (self.in_folder.take().filter(|_| !self.locked), self.layout) {
                    (Some(k), Some(l)) => self.take_out(&l, k, p),
                    _ if self.folder_open => {}
                    _ => match (p.item.filter(|_| !self.locked), self.layout) {
                    (Some(idx), Some(l)) => {
                        // The icon lifts: edit mode, and it is carried.
                        self.editing = true;
                        let (cx, cy) = Self::grab_center(&l, &self.items[idx], scale);
                        self.drag = Some(Drag { idx, x: p.x, y: p.y, ox: cx - p.x, oy: cy - p.y });
                    }
                    (None, Some(l)) => self.menu = Some(Menu { rows: menu_rows(&l, p.x, p.y, scale), opened: now }),
                    _ => {}
                    },
                }
            }
        }
        if !visible {
            self.close_folder();
            self.editing = false;
            self.drag = None;
            self.press = None;
            self.menu = None;
            self.picker = None;
        }
        if !self.editing {
            self.selected = None;
            self.resize = None;
        }
        let ease = |v: &mut f32, target: f32, rate: f32| {
            if animations {
                *v += (target - *v) * (1.0 - (-dt * rate).exp());
                if (*v - target).abs() < 0.002 {
                    *v = target;
                }
            } else {
                *v = target;
            }
        };
        ease(&mut self.edit_t, if self.editing { 1.0 } else { 0.0 }, 10.0);
        ease(&mut self.folder_t, if self.folder_open { 1.0 } else { 0.0 }, 16.0);
        ease(&mut self.shown_t, if visible { 1.0 } else { 0.0 }, 14.0);
        if self.editing {
            self.phase += dt;
        }
        // Items glide to their cells (after a drop or a swap) and widgets
        // grow or shrink to their new size.
        if let Some(l) = self.layout {
            let k = if animations { 1.0 - (-dt * 16.0).exp() } else { 1.0 };
            let mut moving = false;
            for it in &self.items {
                let c = Self::item_rect(&l, it);
                let p = self.glide.entry(it.id.clone()).or_insert((c.x, c.y, c.w, c.h));
                p.0 += (c.x - p.0) * k;
                p.1 += (c.y - p.1) * k;
                p.2 += (c.w - p.2) * k;
                p.3 += (c.h - p.3) * k;
                if (c.x - p.0).abs() + (c.y - p.1).abs() + (c.w - p.2).abs() + (c.h - p.3).abs() > 0.5 {
                    moving = true;
                } else {
                    *p = (c.x, c.y, c.w, c.h);
                }
            }
            let ids: Vec<&String> = self.items.iter().map(|i| &i.id).collect();
            self.glide.retain(|id, _| ids.contains(&id));
            return self.is_moving() || moving;
        }
        self.is_moving()
    }

    /// The finger lifted.
    pub fn release(&mut self, x: f32, y: f32, scale: f32) -> Event {
        if self.resize.take().is_some() {
            self.save();
            return Event::None;
        }
        if self.folder_open {
            self.press = None;
            if self.naming.is_some() {
                return Event::Typing(true);
            }
            if let (Some(k), Some(i)) = (self.in_folder.take().filter(|_| !self.editing), self.folder_at()) {
                if let Some(id) = self.items[i].folder.as_ref().and_then(|f| f.apps.get(k)).cloned() {
                    self.close_folder();
                    return Event::Launch(id);
                }
            }
            return Event::Typing(false);
        }
        if let Some(d) = self.drag.take() {
            if let Some(l) = self.layout {
                if let Some(j) = self.joins(&l, d.idx, x + d.ox, y + d.oy, scale).filter(|_| limits(&self.items[d.idx]).is_none()) {
                    self.join(d.idx, j);
                    return Event::None;
                }
                if limits(&self.items[d.idx]).is_some() {
                    // A widget lands on the block under it when that is
                    // free; otherwise it glides back.
                    let (w, h) = span(&self.items[d.idx]);
                    let r0 = Self::item_rect(&l, &self.items[d.idx]);
                    let (tlx, tly) = (x + d.ox - r0.w * 0.5, y + d.oy - r0.h * 0.5);
                    let col = ((tlx - l.grid.x) / l.cell_w).round().clamp(0.0, (l.cols - w.min(l.cols)) as f32) as u8;
                    let row = ((tly - l.grid.y) / l.cell_h).round().clamp(0.0, (l.rows - h.min(l.rows)) as f32) as u8;
                    if self.area_free(&l, col, row, w, h, Some(d.idx)) {
                        self.items[d.idx].col = col;
                        self.items[d.idx].row = row;
                        self.save();
                    }
                    self.glide.insert(self.items[d.idx].id.clone(), (tlx, tly, r0.w, r0.h));
                    // Put down: its resize frame shows (as Android's).
                    self.selected = Some(d.idx);
                    return Event::None;
                }
                // The cell under the icon's centre; an icon there swaps
                // places (a widget there does not move).
                let blocked = l
                    .cell_at(x + d.ox, y + d.oy - 13.0 * scale)
                    .and_then(|(c, r)| self.occupied(c, r))
                    .is_some_and(|j| j != d.idx && limits(&self.items[j]).is_some());
                if let Some((c, r)) = l.cell_at(x + d.ox, y + d.oy - 13.0 * scale).filter(|_| !blocked) {
                    let from = (self.items[d.idx].col, self.items[d.idx].row);
                    if let Some(j) = self.occupied(c, r).filter(|&j| j != d.idx) {
                        self.items[j].col = from.0;
                        self.items[j].row = from.1;
                    }
                    self.items[d.idx].col = c;
                    self.items[d.idx].row = r;
                    // Glide from where it was let go.
                    let cell = l.cell(c, r);
                    let icon = l.icon_rect(cell, scale);
                    let (gx, gy) = (x + d.ox - icon.w * 0.5 - (icon.x - cell.x), y + d.oy - icon.h * 0.5 - (icon.y - cell.y));
                    self.glide.insert(self.items[d.idx].id.clone(), (gx, gy, cell.w, cell.h));
                    self.selected = None;
                    self.save();
                }
            }
            return Event::None;
        }
        if let Some(menu) = &self.menu {
            // A row acts (tapped, or the holding finger slid onto it); the
            // finger that opened the menu lifts and it stays.
            let tapped = self.press.take().is_some();
            if let Some(a) = menu.rows.iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a) {
                self.menu = None;
                if a == MenuAction::Edit && !self.locked {
                    self.editing = true;
                }
                if a == MenuAction::Widgets {
                    self.picker = Some(Picker { opened: Instant::now(), sheet: Rect::default(), cards: Vec::new() });
                    return Event::None;
                }
                return Event::Menu(a);
            }
            if tapped {
                self.menu = None;
            }
            return Event::None;
        }
        let Some(p) = self.press.take() else { return Event::None };
        if self.editing {
            match self.tools.iter().find(|(r, _)| r.contains(p.x, p.y) && r.contains(x, y)).map(|t| t.1) {
                Some(Tool::Cols(d)) => return Event::Grid(d, 0),
                Some(Tool::Rows(d)) => return Event::Grid(0, d),
                Some(Tool::Widgets) => {
                    self.picker = Some(Picker { opened: Instant::now(), sheet: Rect::default(), cards: Vec::new() });
                    return Event::None;
                }
                Some(Tool::Done) => {
                    self.editing = false;
                    return Event::None;
                }
                None => {}
            }
        }
        if p.moved {
            return Event::None;
        }
        match p.item {
            Some(i) if !self.editing => match (widget(&self.items[i]), self.layout) {
                (Some(k), Some(l)) => match crate::homewidgets::hit(k, inset(Self::item_rect(&l, &self.items[i]), scale), scale, x, y) {
                    crate::homewidgets::Hit::None => Event::None,
                    h => Event::Widget(h),
                },
                (Some(_), None) => Event::None,
                (None, Some(l)) if self.items[i].folder.is_some() => {
                    let (it, r) = (&self.items[i], tile(&l, &self.items[i], scale));
                    let f = it.folder.as_ref().unwrap();
                    let hit = slots_of(it, r).into_iter().find(|(r, _)| r.contains(x, y)).map(|s| s.1);
                    match hit {
                        // (As small as an icon it only opens.)
                        Some(Slot::App(k)) if span(it) != (1, 1) => Event::Launch(f.apps[k].clone()),
                        _ => {
                            self.open_folder(i);
                            Event::None
                        }
                    }
                }
                (None, _) => Event::Launch(self.items[i].id.clone()),
            },
            // Editing: a tap on a widget shows its resize frame; a folder
            // opens with its styles too.
            Some(i) => {
                if self.items[i].folder.is_some() {
                    self.open_folder(i);
                }
                self.selected = limits(&self.items[i]).is_some().then_some(i);
                Event::None
            }
            None if self.editing => {
                self.editing = false;
                self.selected = None;
                Event::None
            }
            _ => Event::Tap,
        }
    }

    /// Paint the icons (and the menu) at `self.shown_t`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        screen: Rect,
        apps: &AppIndex,
        icon_cache: &mut IconCache,
        theme: &Theme,
        text: &mut TextEngine,
        quads: &mut Vec<TextQuad>,
        scene: &mut Scene,
        scale: f32,
        weight: leafy_core::config::IconWeight,
        look: leafy_core::config::GridLook,
        wctx: &crate::homewidgets::Ctx,
    ) {
        self.ensure_loaded(apps);
        let l = layout_for(screen, scale, look);
        let labels = look.labels;
        if self.layout != Some(l) {
            self.layout = Some(l);
            self.fit(&l);
        }
        let t = self.shown_t;
        if t <= 0.002 {
            return;
        }
        let start = scene.cmds.len();
        let et = self.edit_t;
        let label_px = LABEL_PX * scale;
        // Where the carried icon would land.
        if let Some(d) = self.drag.filter(|d| limits(&self.items[d.idx]).is_none()) {
            if let Some(j) = self.joins(&l, d.idx, d.x + d.ox, d.y + d.oy, scale) {
                let (r, pad) = (tile(&l, &self.items[j], scale), 9.0 * scale);
                scene.push_solid(Rect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, r.h + 2.0 * pad), r.w.min(r.h) * 0.24 + pad, theme.roles.primary.with_alpha(0.45));
            } else if let Some((c, r)) = l.cell_at(d.x + d.ox, d.y + d.oy - 13.0 * scale) {
                let cell = l.cell(c, r);
                let icon = l.icon_rect(cell, scale);
                let pad = 8.0 * scale;
                let slot = Rect::new(icon.x - pad, icon.y - pad, icon.w + pad * 2.0, icon.h + pad * 2.0);
                scene.push_solid(slot, slot.w * 0.3, Color::WHITE.with_alpha(0.16));
            }
        }
        let mut carried: Option<(Rect, usize)> = None;
        for (i, it) in self.items.iter().enumerate() {
            if it.col >= PARKED {
                continue;
            }
            if limits(it).is_some() {
                if self.drag.is_some_and(|d| d.idx == i) {
                    continue;
                }
                let r0 = Self::item_rect(&l, it);
                let g = self.glide.get(&it.id).copied().unwrap_or((r0.x, r0.y, r0.w, r0.h));
                let mut r = Rect::new(g.0, g.1, g.2, g.3);
                let selected = self.selected == Some(i);
                if et > 0.001 && !selected {
                    // Widgets float too, a little less than icons.
                    let ph = self.phase * 1.7 + i as f32 * 1.37;
                    r = Rect::new(r.x + (ph * 0.7).sin() * 0.8 * scale * et, r.y + ph.sin() * 1.6 * scale * et, r.w, r.h);
                }
                let ir = inset(r, scale);
                if let Some(f) = &it.folder {
                    // (Under its own open panel it would be there twice.)
                    if self.folder.as_ref() != Some(&it.id) || self.folder_t < 0.999 {
                        let tr = along(tile(&l, it, scale), r0, r);
                        let pressed = self.press.filter(|p| p.item == Some(i) && !p.moved && !self.editing).and_then(|p| slots_of(it, tr).into_iter().find(|s| s.0.contains(p.x, p.y))).map(|s| s.1);
                        Pen { apps, icons: icon_cache, theme, text, quads, scene, scale }.tile(f, tr, span(it), pressed, wctx);
                        if labels {
                            label(text, quads, scene, &f.name, tr, r.w, label_px, scale);
                        }
                    }
                } else if let Some(k) = widget(it) {
                    crate::homewidgets::paint(k, ir, wctx, theme, text, quads, scene, scale, weight);
                }
                if selected && et > 0.02 {
                    let hs: Vec<Rect> = handle_rects(ir, scale).iter().map(|h| h.0).collect();
                    let start = scene.cmds.len();
                    crate::homewidgets::paint_frame(scene, ir, theme, scale, &hs);
                    if et < 0.999 {
                        scene.fade_from(start, et);
                    }
                }
                if et > 0.02 {
                    let b = Self::badge(&l, it, scale);
                    let b = Rect::new(b.x + (r.x - r0.x), b.y + (r.y - r0.y), b.w * et, b.h * et);
                    scene.push_solid(b, b.w * 0.5, theme.roles.container_highest.with_alpha(0.95));
                    let (bw, bh) = (b.w * 0.46, 2.4 * scale * et);
                    scene.push_solid(Rect::new(b.x + (b.w - bw) * 0.5, b.y + (b.h - bh) * 0.5, bw, bh), bh * 0.5, theme.roles.on_surface);
                }
                continue;
            }
            let Some(app) = apps.entries.iter().find(|e| e.id == it.id) else { continue };
            let cell = l.cell(it.col, it.row);
            let (gx, gy) = self.glide.get(&it.id).map(|g| (g.0, g.1)).unwrap_or((cell.x, cell.y));
            let moved = Rect::new(gx, gy, cell.w, cell.h);
            let mut icon = l.icon_rect(moved, scale);
            if self.drag.is_some_and(|d| d.idx == i) {
                carried = Some((icon, i));
                continue;
            }
            if et > 0.001 {
                // Floating: each icon bobs and sways on its own phase.
                let ph = self.phase * 2.1 + i as f32 * 1.37;
                let (dx, dy) = ((ph * 0.73).sin() * 1.4 * scale * et, ph.sin() * 2.6 * scale * et - 2.0 * scale * et);
                icon = Rect::new(icon.x + dx, icon.y + dy, icon.w, icon.h);
                scene.push_shadow_off(icon, 6.0 * scale * et, icon.w * 0.3, Color::BLACK.with_alpha(0.22 * et), 16.0 * scale);
            }
            let pressed = self.press.is_some_and(|p| p.item == Some(i) && !p.moved);
            let shown = if pressed { Rect::new(icon.x + icon.w * 0.05, icon.y + icon.h * 0.05, icon.w * 0.9, icon.h * 0.9) } else { icon };
            crate::shell::paint_app_icon(shown, app, icon_cache, theme, text, scene);
            if labels {
                label(text, quads, scene, &app.name, icon, cell.w, label_px, scale);
            }
            if et > 0.02 {
                let b = Self::badge(&l, it, scale);
                let b = Rect::new(b.x + (icon.x - l.icon_rect(cell, scale).x), b.y + (icon.y - l.icon_rect(cell, scale).y), b.w * et, b.h * et);
                scene.push_solid(b, b.w * 0.5, theme.roles.container_highest.with_alpha(0.95));
                let (bw, bh) = (b.w * 0.46, 2.4 * scale * et);
                scene.push_solid(Rect::new(b.x + (b.w - bw) * 0.5, b.y + (b.h - bh) * 0.5, bw, bh), bh * 0.5, theme.roles.on_surface);
            }
        }
        if let Some(d) = self.drag {
            if limits(&self.items[d.idx]).is_some() {
                // The block it would land on, then the widget at the finger.
                let (w, h) = span(&self.items[d.idx]);
                let r0 = Self::item_rect(&l, &self.items[d.idx]);
                let (tlx, tly) = (d.x + d.ox - r0.w * 0.5, d.y + d.oy - r0.h * 0.5);
                let col = ((tlx - l.grid.x) / l.cell_w).round().clamp(0.0, (l.cols - w.min(l.cols)) as f32) as u8;
                let row = ((tly - l.grid.y) / l.cell_h).round().clamp(0.0, (l.rows - h.min(l.rows)) as f32) as u8;
                if self.area_free(&l, col, row, w, h, Some(d.idx)) {
                    let c = l.cell(col, row);
                    scene.push_solid(Rect::new(c.x + 4.0 * scale, c.y + 4.0 * scale, r0.w - 8.0 * scale, r0.h - 8.0 * scale), 28.0 * scale, Color::WHITE.with_alpha(0.16));
                }
                let r = Rect::new(tlx + 6.0 * scale, tly + 6.0 * scale, r0.w - 12.0 * scale, r0.h - 12.0 * scale);
                if widget(&self.items[d.idx]).is_some() {
                    scene.push_shadow_off(r, 10.0 * scale, 28.0 * scale, Color::BLACK.with_alpha(0.25), 24.0 * scale);
                }
                let it = &self.items[d.idx];
                if let Some(f) = &it.folder {
                    let tr = along(tile(&l, it, scale), r0, Rect::new(tlx, tly, r0.w, r0.h));
                    Pen { apps, icons: icon_cache, theme, text, quads, scene, scale }.tile(f, tr, span(it), None, wctx);
                } else if let Some(k) = widget(it) {
                    crate::homewidgets::paint(k, r, wctx, theme, text, quads, scene, scale, weight);
                }
            }
        }
        if let (Some((icon0, i)), Some(d)) = (carried, self.drag) {
            if let Some(app) = apps.entries.iter().find(|e| e.id == self.items[i].id) {
                let k = 1.12;
                let (w, h) = (icon0.w * k, icon0.h * k);
                let icon = Rect::new(d.x + d.ox - w * 0.5, d.y + d.oy - h * 0.5, w, h);
                scene.push_shadow_off(icon, 10.0 * scale, w * 0.3, Color::BLACK.with_alpha(0.3), 24.0 * scale);
                crate::shell::paint_app_icon(icon, app, icon_cache, theme, text, scene);
            }
        }
        self.tools.clear();
        if et > 0.02 && self.picker.is_none() {
            self.paint_tools(screen, &l, theme, text, quads, scene, scale, weight);
        }
        if self.folder_t > 0.002 {
            if let Some((i, p)) = self.panel(&l, scale) {
                // The rest steps back.
                scene.fade_from(start, 1.0 - 0.6 * self.folder_t);
                scene.push_solid(screen, 0.0, theme.roles.scrim.with_alpha(0.2 * self.folder_t));
                let it = &self.items[i];
                let mut pen = Pen { apps, icons: icon_cache, theme, text, quads, scene, scale };
                p.paint(&mut pen, it.folder.as_ref().unwrap(), span(it), self.naming.as_deref(), self.in_folder, labels, self.folder_t, tile(&l, it, scale));
            }
        }
        if let Some(picker) = self.picker.as_mut() {
            paint_picker(picker, screen, wctx, theme, text, quads, scene, scale, weight);
        }
        if let Some(menu) = self.menu.as_mut() {
            let px = 15.0 * scale;
            let need = menu.rows.iter().map(|(_, a)| text.measure(a.label(), crate::fonts::MEDIUM, px)).fold(0.0, f32::max) + 54.0 * scale + 22.0 * scale;
            crate::drawer::fit_menu_width(&mut menu.rows, need, (screen.x + 12.0 * scale, screen.right() - 12.0 * scale));
            paint_menu(menu, theme, text, quads, scene, scale, weight);
        }
        if t < 0.999 {
            scene.fade_from(start, t);
            let origin = (screen.x + screen.w * 0.5, screen.y + screen.h * 0.5);
            scene.transform_from(start, origin, 0.94 + 0.06 * t, 0.0, 0.0);
        }
    }
}

impl Home {
    /// While editing, where the dock was: the grid's size, widgets, done.
    #[allow(clippy::too_many_arguments)]
    fn paint_tools(&mut self, screen: Rect, l: &Layout, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32, weight: leafy_core::config::IconWeight) {
        use iconfont::glyph;
        use leafy_core::i18n::t;
        let roles = &theme.roles;
        let start = scene.cmds.len();
        let px = 14.0 * s;
        let steps = [(t("Columns"), l.cols, Tool::Cols(-1), Tool::Cols(1)), (t("Rows"), l.rows, Tool::Rows(-1), Tool::Rows(1))];
        let (b, gap, pad) = (44.0 * s, 8.0 * s, 10.0 * s);
        // Narrow: the numbers alone.
        let words = screen.w > 640.0 * s;
        let mid = |text: &TextEngine, name: &str, n: u8| {
            let v = if words { format!("{name}  {n}") } else { n.to_string() };
            (text.measure(&v, crate::fonts::MEDIUM, px) + 16.0 * s, v)
        };
        let ends = [(t("Widgets"), Tool::Widgets), (t("Done"), Tool::Done)];
        let end_w = |text: &TextEngine, name: &str| text.measure(name, crate::fonts::MEDIUM, px) + 32.0 * s;
        let w = 2.0 * pad + steps.iter().map(|x| mid(text, x.0, x.1).0 + 2.0 * b + 2.0 * gap).sum::<f32>() + ends.iter().map(|e| end_w(text, e.0)).sum::<f32>() + gap;
        let bar = Rect::new(screen.x + (screen.w - w) * 0.5, screen.bottom() - 120.0 * s, w, b + 2.0 * pad);
        scene.push_glass(bar, bar.h * 0.5, theme.panel_glass(roles.container, 0.96));
        let mut x = bar.x + pad;
        let y = bar.y + pad;
        let mut put = |scene: &mut Scene, text: &mut TextEngine, r: Rect, s: &str, color| {
            let w = text.measure(s, crate::fonts::MEDIUM, px);
            quads.clear();
            text.layout(s, crate::fonts::MEDIUM, px, r.x + (r.w - w) * 0.5, r.y + r.h * 0.5 + px * 0.36, color, quads);
            scene.push_text(quads, None);
        };
        for (name, n, less, more) in steps {
            let (mw, v) = mid(text, name, n);
            for (r, ch, tool) in [(Rect::new(x, y, b, b), glyph::MINUS, less), (Rect::new(x + b + mw, y, b, b), glyph::PLUS, more)] {
                crate::pane(scene, theme, r, Corners::uniform(b * 0.5), roles.container_highest);
                let i = 20.0 * s;
                iconfont::draw(scene, text, Rect::new(r.x + (b - i) * 0.5, r.y + (b - i) * 0.5, i, i), ch, weight, roles.on_surface);
                self.tools.push((r, tool));
            }
            put(scene, text, Rect::new(x + b, y, mw, b), &v, roles.on_surface);
            x += 2.0 * b + mw + 2.0 * gap;
        }
        for (name, tool) in ends {
            let r = Rect::new(x, y, end_w(text, name), b);
            let done = tool == Tool::Done;
            let (bg, fg) = if done { (roles.primary, roles.on_primary) } else { (roles.container_highest, roles.on_surface) };
            crate::pane(scene, theme, r, Corners::uniform(b * if done { 0.3 } else { 0.5 }), bg);
            put(scene, text, r, name, fg);
            self.tools.push((r, tool));
            x = r.right() + gap;
        }
        if self.edit_t < 0.999 {
            scene.fade_from(start, self.edit_t);
        }
    }
}

/// A widget is drawn a little inside its cells.
fn inset(r: Rect, scale: f32) -> Rect {
    Rect::new(r.x + 6.0 * scale, r.y + 6.0 * scale, (r.w - 12.0 * scale).max(0.0), (r.h - 12.0 * scale).max(0.0))
}

/// Touch areas of the resize handles of a widget drawn at `r`.
fn handle_rects(r: Rect, scale: f32) -> [(Rect, Edge); 4] {
    let d = 44.0 * scale;
    let o = 4.0 * scale;
    let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    let at = |x: f32, y: f32| Rect::new(x - d * 0.5, y - d * 0.5, d, d);
    [(at(r.x - o, cy), Edge::Left), (at(r.right() + o, cy), Edge::Right), (at(cx, r.y - o), Edge::Top), (at(cx, r.bottom() + o), Edge::Bottom)]
}

/// The column of an item that has no room on the grid.
const PARKED: u8 = 240;

fn widget(it: &Item) -> Option<crate::homewidgets::Kind> {
    crate::homewidgets::Kind::from_id(&it.id)
}

const FOLDER: &str = "folder:";

/// Cells: usual, least, most.
type Limits = ((u8, u8), (u8, u8), (u8, u8));

/// Of a widget or a folder; an app always takes one cell.
fn limits(it: &Item) -> Option<Limits> {
    if it.folder.is_some() {
        return Some(((1, 1), (1, 1), (4, 4)));
    }
    widget(it).map(|k| (k.size(), k.min_size(), k.max_size()))
}

/// Cells an item takes.
fn span(it: &Item) -> (u8, u8) {
    limits(it)
        .map(|((dw, dh), (nw, nh), (xw, xh))| (if it.w == 0 { dw } else { it.w.clamp(nw, xw) }, if it.h == 0 { dh } else { it.h.clamp(nh, xh) }))
        .unwrap_or((1, 1))
}

/// A folder's tile: in line with the icons around it.
fn tile(l: &Layout, it: &Item, scale: f32) -> Rect {
    let (w, h) = span(it);
    let a = l.icon_rect(l.cell(it.col, it.row), scale);
    let b = l.icon_rect(l.cell(it.col + w - 1, it.row + h - 1), scale);
    Rect::new(a.x, a.y, b.right() - a.x, b.bottom() - a.y)
}

/// Where a folder's apps are in its tile `r`.
fn slots_of(it: &Item, r: Rect) -> Vec<(Rect, Slot)> {
    it.folder.as_ref().map(|f| homefolders::slots(f.style, r, span(it), f.apps.len())).unwrap_or_default()
}

/// `r`, which belongs to a block at `from`, with the block drawn at `to`.
fn along(r: Rect, from: Rect, to: Rect) -> Rect {
    let (kx, ky) = (to.w / from.w.max(1.0), to.h / from.h.max(1.0));
    Rect::new(to.x + (r.x - from.x) * kx, to.y + (r.y - from.y) * ky, r.w * kx, r.h * ky)
}

fn covers(it: &Item, c: u8, r: u8) -> bool {
    let (w, h) = span(it);
    c >= it.col && (c as u16) < it.col as u16 + w as u16 && r >= it.row && (r as u16) < it.row as u16 + h as u16
}

/// The widget picker: a glass sheet from the bottom, two columns of cards,
/// each with the widget drawn as its preview and its name and size.
#[allow(clippy::too_many_arguments)]
fn paint_picker(
    p: &mut Picker,
    screen: Rect,
    wctx: &crate::homewidgets::Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    weight: leafy_core::config::IconWeight,
) {
    use crate::homewidgets::Kind;
    let s = scale;
    let gap = 12.0 * s;
    let pad = 20.0 * s;
    let head = 64.0 * s;
    let kinds = Kind::all();
    // As many columns as it takes to have them all on the screen.
    let room = screen.h * 0.94 - head - pad - 32.0 * s;
    let most = (((screen.w - 32.0 * s) / (200.0 * s)) as usize).max(2);
    let cols = (2..most).find(|c| kinds.len().div_ceil(*c) as f32 * (168.0 * s + gap) <= room).unwrap_or(most);
    let rows = kinds.len().div_ceil(cols);
    let w = (screen.w - 32.0 * s).min(cols as f32 * 380.0 * s);
    let card_w = (w - pad * 2.0 - gap * (cols - 1) as f32) / cols as f32;
    let card_h = (168.0 * s).min(room / rows as f32 - gap);
    let h = head + rows as f32 * (card_h + gap) + pad + 32.0 * s;
    let sheet = Rect::new(screen.x + (screen.w - w) * 0.5, screen.bottom() - h, w, h);
    p.sheet = sheet;
    p.cards = kinds
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let (c, r) = (i % cols, i / cols);
            (Rect::new(sheet.x + pad + c as f32 * (card_w + gap), sheet.y + head + r as f32 * (card_h + gap), card_w, card_h), *k)
        })
        .collect();
    let e = {
        let t = (p.opened.elapsed().as_secs_f32() / 0.32).min(1.0);
        1.0 - (1.0 - t).powi(3)
    };
    let start = scene.cmds.len();
    scene.push_solid(screen, 0.0, theme.roles.scrim.with_alpha(0.3 * e));
    let sheet_start = scene.cmds.len();
    let corner = 28.0 * s;
    let corners = leafy_render::scene::Corners { tl: corner, tr: corner, br: 0.0, bl: 0.0 };
    // Android's picker: an opaque surface (nothing under it shows through,
    // and no blur to pay for).
    scene.push_solid_corners(sheet, corners, theme.roles.container_low);
    let handle = Rect::new(sheet.x + (sheet.w - 32.0 * s) * 0.5, sheet.y + 10.0 * s, 32.0 * s, 4.0 * s);
    scene.push_solid(handle, handle.h * 0.5, theme.roles.on_surface_variant.with_alpha(0.4));
    let px = 20.0 * s;
    quads.clear();
    text.layout(leafy_core::i18n::t("Widgets"), crate::fonts::MEDIUM, px, sheet.x + pad, sheet.y + 26.0 * s + px, theme.roles.on_surface, quads);
    scene.push_text(quads, None);
    for (r, k) in &p.cards {
        // Darker wells, so the widgets' own cards stand out in them.
        scene.push_solid(*r, 24.0 * s, theme.roles.container_lowest.with_alpha(0.85));
        // The preview keeps the widget's shape on the grid.
        let (cw, ch) = k.size();
        let area = Rect::new(r.x + 12.0 * s, r.y + 12.0 * s, r.w - 24.0 * s, r.h - 52.0 * s);
        let aspect = (cw as f32 * CELL_W_DP) / (ch as f32 * CELL_H_DP);
        let (pw, ph) = if area.w / area.h > aspect { (area.h * aspect, area.h) } else { (area.w, area.w / aspect) };
        let prev = Rect::new(area.x + (area.w - pw) * 0.5, area.y + (area.h - ph) * 0.5, pw, ph);
        // The clock is white text: give it the wallpaper's darkness.
        if *k == Kind::Clock {
            scene.push_solid(prev, 18.0 * s, Color::BLACK.with_alpha(0.25));
        }
        crate::homewidgets::paint(*k, prev, wctx, theme, text, quads, scene, s * (ph / (ch as f32 * CELL_H_DP * s)).min(1.0), weight);
        let lpx = 14.0 * s;
        let name = format!("{}  ·  {}×{}", k.label(), cw, ch);
        quads.clear();
        text.layout(&name, crate::fonts::MEDIUM, lpx, r.x + 16.0 * s, r.bottom() - 16.0 * s, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(*r));
    }
    if e < 0.999 {
        scene.transform_from(sheet_start, (0.0, 0.0), 1.0, 0.0, (1.0 - e) * h);
        scene.fade_from(start, e.max(0.01));
    }
}

/// White label under the icon with a soft dark shadow (readable on any
/// wallpaper, as Launcher3's).
#[allow(clippy::too_many_arguments)]
fn label(text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, name: &str, icon: Rect, max_w: f32, px: f32, scale: f32) {
    let mut s = name.to_string();
    while text.measure(&s, crate::fonts::MEDIUM, px) > max_w - 8.0 * scale && s.chars().count() > 2 {
        s.pop();
        while s.ends_with(' ') {
            s.pop();
        }
        if text.measure(&format!("{s}…"), crate::fonts::MEDIUM, px) <= max_w - 8.0 * scale {
            s.push('…');
            break;
        }
    }
    let w = text.measure(&s, crate::fonts::MEDIUM, px);
    let (x, y) = (icon.x + (icon.w - w) * 0.5, icon.bottom() + 10.0 * scale + px);
    quads.clear();
    text.layout(&s, crate::fonts::MEDIUM, px, x, y + 1.0 * scale, Color::BLACK.with_alpha(0.45), quads);
    scene.push_text(quads, None);
    quads.clear();
    text.layout(&s, crate::fonts::MEDIUM, px, x, y, Color::WHITE, quads);
    scene.push_text(quads, None);
}

fn menu_rows(l: &Layout, x: f32, y: f32, scale: f32) -> Vec<(Rect, MenuAction)> {
    let w = MENU_W_DP * scale;
    let row = MENU_ROW_DP * scale;
    let gap = MENU_GAP_DP * scale;
    let n = MenuAction::ALL.len() as f32;
    let h = n * row + (n - 1.0) * gap;
    let area = Rect::new(l.grid.x, l.grid.y - 20.0 * scale, l.grid.w, l.grid.h + 40.0 * scale);
    let mx = (x - w * 0.5).clamp(area.x, area.right() - w);
    let my = if y + h + 12.0 * scale <= area.bottom() { y + 12.0 * scale } else { (y - 12.0 * scale - h).max(area.y) };
    MenuAction::ALL.iter().enumerate().map(|(i, a)| (Rect::new(mx, my + i as f32 * (row + gap), w, row), *a)).collect()
}

fn paint_menu(menu: &Menu, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32, weight: leafy_core::config::IconWeight) {
    let b = menu.bounds();
    let grow = (menu.opened.elapsed().as_secs_f32() / 0.18).min(1.0);
    let ease = 1.0 - (1.0 - grow).powi(3);
    let start = scene.cmds.len();
    // One for all rows, round as the outermost corners are.
    scene.push_shadow_off(menu.bounds(), 3.0 * scale, MENU_OUTER_DP * scale, Color::BLACK.with_alpha(0.2), 10.0 * scale);
    let n = menu.rows.len();
    for (k, (r, a)) in menu.rows.iter().enumerate() {
        let (outer, inner) = (MENU_OUTER_DP * scale, MENU_INNER_DP * scale);
        let top = if k == 0 { outer } else { inner };
        let bottom = if k + 1 == n { outer } else { inner };
        scene.push_glass_corners(*r, Corners { tl: top, tr: top, br: bottom, bl: bottom }, theme.panel_glass(theme.roles.container_high, 0.96));
        let isz = 22.0 * scale;
        iconfont::draw(scene, text, Rect::new(r.x + 18.0 * scale, r.y + (r.h - isz) * 0.5, isz, isz), a.glyph(), weight, theme.roles.on_surface);
        let px = 15.0 * scale;
        quads.clear();
        text.layout(a.label(), crate::fonts::MEDIUM, px, r.x + 54.0 * scale, r.y + r.h * 0.5 + px * 0.36, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(*r));
    }
    if ease < 0.999 {
        scene.fade_from(start, ease);
        scene.transform_from(start, (b.x + b.w * 0.5, b.y), 0.9 + 0.1 * ease, 0.0, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Home {
        let mut h = Home { loaded: true, ..Default::default() };
        h.layout = Some(layout_for(Rect::new(0.0, 0.0, 1280.0, 800.0), 1.0, Default::default()));
        h.items = vec![Item { id: "a".into(), col: 0, row: 0, ..Default::default() }, Item { id: "b".into(), col: 1, row: 0, ..Default::default() }];
        h
    }

    #[test]
    fn items_round_trip_and_the_grid_fits_the_screen() {
        let items = home().items;
        assert_eq!(parse(&serialize(&items)), items);
        let l = layout_for(Rect::new(0.0, 0.0, 1280.0, 800.0), 1.0, Default::default());
        assert!(l.cols >= 4 && l.rows >= 3, "{l:?}");
        assert!(l.grid.bottom() < 800.0 - 140.0, "clear of the dock: {l:?}");
        let c = l.cell(2, 1);
        assert_eq!(l.cell_at(c.x + 5.0, c.y + 5.0), Some((2, 1)));
    }

    #[test]
    fn a_tap_launches_a_hold_lifts_the_icon_into_edit_mode_and_a_drop_swaps() {
        let mut h = home();
        let l = h.layout.unwrap();
        let a = l.icon_rect(l.cell(0, 0), 1.0);
        let t0 = Instant::now();
        h.press(a.x + 10.0, a.y + 10.0, t0, 1.0);
        assert_eq!(h.release(a.x + 10.0, a.y + 10.0, 1.0), Event::Launch("a".into()));
        // Held: edit mode, carried to b's cell, b takes a's.
        h.press(a.x + 10.0, a.y + 10.0, t0, 1.0);
        h.tick(t0 + LONG_PRESS, 0.016, true, true, 1.0);
        assert!(h.editing && h.drag.is_some());
        // (Beside its middle: right on it they become a folder.)
        let b = l.icon_rect(l.cell(1, 0), 1.0);
        h.motion(b.x + 40.0, b.y + 10.0, 1.0);
        h.release(b.x + 40.0, b.y + 10.0, 1.0);
        let pos = |id: &str| h.items.iter().find(|i| i.id == id).map(|i| (i.col, i.row)).unwrap();
        assert_eq!((pos("a"), pos("b")), ((1, 0), (0, 0)));
        // A tap on the wallpaper ends editing.
        let empty = l.cell(3, 2);
        h.press(empty.x + 5.0, empty.y + 5.0, t0, 1.0);
        h.release(empty.x + 5.0, empty.y + 5.0, 1.0);
        assert!(!h.editing);
    }

    #[test]
    fn a_widget_takes_a_block_of_cells_and_moves_only_where_it_fits() {
        use crate::homewidgets::Kind;
        let mut h = home();
        let l = h.layout.unwrap();
        assert!(h.add_widget(Kind::Clock));
        assert!(!h.add_widget(Kind::Clock), "once");
        let w = h.items.iter().find(|i| i.id == Kind::Clock.id()).unwrap().clone();
        // Beside the two icons on row 0: the first free 4×2 block.
        assert_eq!((w.col, w.row), (2, 0));
        assert!(h.occupied(5, 1).is_some(), "the block is taken");
        // An icon dropped on it stays where it was.
        let t0 = Instant::now();
        let a = l.icon_rect(l.cell(0, 0), 1.0);
        h.editing = true;
        h.press(a.x + a.w * 0.5, a.y + a.h * 0.5, t0, 1.0);
        let target = l.icon_rect(l.cell(3, 1), 1.0);
        h.motion(target.x + 10.0, target.y + 10.0, 1.0);
        h.release(target.x + 10.0, target.y + 10.0, 1.0);
        assert_eq!(h.items.iter().find(|i| i.id == "a").map(|i| (i.col, i.row)), Some((0, 0)));
        // The widget dragged one row down lands there.
        let idx = h.items.iter().position(|i| i.id == Kind::Clock.id()).unwrap();
        let r = Home::item_rect(&l, &h.items[idx]);
        h.press(r.x + r.w * 0.5, r.y + r.h * 0.5, t0, 1.0);
        h.motion(r.x + r.w * 0.5, r.y + r.h * 0.5 + l.cell_h, 1.0);
        h.release(r.x + r.w * 0.5, r.y + r.h * 0.5 + l.cell_h, 1.0);
        assert_eq!((h.items[idx].col, h.items[idx].row), (2, 1));
    }

    #[test]
    fn a_smaller_grid_parks_what_does_not_fit_and_a_bigger_one_restores_it() {
        use crate::homewidgets::Kind;
        let mut h = home();
        let big = h.layout.unwrap();
        assert!(big.cols >= 8);
        h.items.push(Item { id: Kind::Clock.id().into(), col: 4, row: 0, ..Default::default() });
        h.save();
        // A tiny first frame: 4×3 cells.
        let small = layout_for(Rect::new(0.0, 0.0, 400.0, 500.0), 1.0, Default::default());
        h.fit(&small);
        let clock = |h: &Home| h.items.iter().find(|i| i.id == Kind::Clock.id()).map(|i| (i.col, i.row)).unwrap();
        assert!(clock(&h).0 < small.cols, "moved onto the small grid: {:?}", clock(&h));
        for (i, a) in h.items.iter().enumerate() {
            for b in &h.items[i + 1..] {
                if a.col < PARKED && b.col < PARKED {
                    assert!(!covers(b, a.col, a.row) && !covers(a, b.col, b.row), "{a:?} overlaps {b:?}");
                }
            }
        }
        h.fit(&big);
        assert_eq!(clock(&h), (4, 0), "back where it was saved");
        assert_eq!(h.items[0].col, 0);
    }

    #[test]
    fn a_tapped_widget_resizes_by_its_edge_handles_within_its_range() {
        use crate::homewidgets::Kind;
        let mut h = home();
        let l = h.layout.unwrap();
        assert!(h.add_widget(Kind::Clock));
        let idx = h.items.iter().position(|i| i.id == Kind::Clock.id()).unwrap();
        let t0 = Instant::now();
        h.editing = true;
        let r = Home::item_rect(&l, &h.items[idx]);
        h.press(r.x + r.w * 0.5, r.y + r.h * 0.5, t0, 1.0);
        h.release(r.x + r.w * 0.5, r.y + r.h * 0.5, 1.0);
        assert_eq!(h.selected, Some(idx), "a tap shows the frame");
        // The right edge one cell in: 3 wide.
        let (hr, _) = Home::handles(&l, &h.items[idx], 1.0)[1];
        let (x, y) = (hr.x + hr.w * 0.5, hr.y + hr.h * 0.5);
        h.press(x, y, t0, 1.0);
        assert!(h.resize.is_some());
        h.motion(x - l.cell_w, y, 1.0);
        h.release(x - l.cell_w, y, 1.0);
        assert_eq!(span(&h.items[idx]), (3, 2));
        // The bottom edge far down: as tall as it may be (3 rows).
        let (hb, _) = Home::handles(&l, &h.items[idx], 1.0)[3];
        let (x, y) = (hb.x + hb.w * 0.5, hb.y + hb.h * 0.5);
        h.press(x, y, t0, 1.0);
        h.motion(x, y + l.cell_h * 5.0, 1.0);
        h.release(x, y + l.cell_h * 5.0, 1.0);
        assert_eq!(span(&h.items[idx]), (3, 3));
        // The left edge onto an icon: it does not grow over it.
        let (hl, _) = Home::handles(&l, &h.items[idx], 1.0)[0];
        let (x, y) = (hl.x + hl.w * 0.5, hl.y + hl.h * 0.5);
        h.press(x, y, t0, 1.0);
        h.motion(x - l.cell_w * 2.0, y, 1.0);
        h.release(x - l.cell_w * 2.0, y, 1.0);
        assert_eq!((h.items[idx].col, span(&h.items[idx])), (2, (3, 3)), "icons a, b are in columns 0, 1");
        // Saved with its size.
        assert!(serialize(&h.saved).contains("widget:clock 2 0 3 3"));
    }

    #[test]
    fn icons_make_a_folder_which_grows_and_gives_them_back() {
        let mut h = home();
        h.items.push(Item { id: "c".into(), col: 2, row: 0, ..Default::default() });
        h.save();
        let l = h.layout.unwrap();
        let t0 = Instant::now();
        let mid = |r: Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let carry = |h: &mut Home, from: (f32, f32), to: (f32, f32)| {
            h.editing = true;
            h.press(from.0, from.1, t0, 1.0);
            h.motion(to.0, to.1, 1.0);
            h.release(to.0, to.1, 1.0);
        };
        let at = |c: u8| mid(l.icon_rect(l.cell(c, 0), 1.0));
        carry(&mut h, at(0), at(1));
        carry(&mut h, at(2), at(1));
        assert_eq!(h.items.len(), 1);
        assert_eq!(h.items[0].folder.as_ref().unwrap().apps, ["b", "a", "c"]);
        assert_eq!(parse(&serialize(&h.items)), h.items);
        // Small: a tap opens it. 2×2 from the panel, then a tap starts an app.
        h.editing = false;
        let tap = |h: &mut Home, p: (f32, f32)| {
            h.press(p.0, p.1, t0, 1.0);
            h.release(p.0, p.1, 1.0)
        };
        assert_eq!(tap(&mut h, at(1)), Event::None);
        assert!(h.folder_open);
        assert!(h.panel(&l, 1.0).unwrap().1.sizes.is_empty(), "the options are for editing");
        h.close_folder();
        h.editing = true;
        tap(&mut h, at(1));
        let p = h.panel(&l, 1.0).unwrap().1;
        tap(&mut h, mid(p.sizes[2].0));
        tap(&mut h, mid(p.styles[1].0));
        assert_eq!((span(&h.items[0]), h.items[0].folder.as_ref().unwrap().style), ((2, 2), Style::Category));
        assert_eq!(tap(&mut h, mid(p.name)), Event::Typing(true));
        h.key(0xff08, None);
        h.key('x' as u32, Some('x'));
        assert!(h.key(0xff0d, None));
        assert!(h.items[0].folder.as_ref().unwrap().name.ends_with('x'));
        tap(&mut h, (p.rect.x - 5.0, p.rect.y));
        assert!(!h.folder_open);
        h.editing = false;
        let first = slots_of(&h.items[0], tile(&l, &h.items[0], 1.0))[0].0;
        assert_eq!(tap(&mut h, mid(first)), Event::Launch("b".into()));
        // Held in the open folder: out, and with one left no folder.
        for c in 5..7 {
            h.editing = false;
            h.open_folder(0);
            let p = h.panel(&l, 1.0).unwrap().1;
            let (x, y) = mid(p.apps[0]);
            h.press(x, y, t0, 1.0);
            h.tick(t0 + LONG_PRESS, 0.016, true, true, 1.0);
            assert!(h.drag.is_some() && !h.folder_open);
            let (x, y) = mid(l.icon_rect(l.cell(c, 1), 1.0));
            h.motion(x, y, 1.0);
            h.release(x, y, 1.0);
        }
        let mut left: Vec<&str> = h.items.iter().map(|i| i.id.as_str()).collect();
        left.sort();
        assert_eq!(left, ["a", "b", "c"]);
        assert!(h.items.iter().all(|i| i.folder.is_none()));
    }

    #[test]
    fn holding_the_wallpaper_opens_the_menu() {
        let mut h = home();
        let l = h.layout.unwrap();
        let empty = l.cell(3, 2);
        let t0 = Instant::now();
        h.press(empty.x + 5.0, empty.y + 5.0, t0, 1.0);
        h.tick(t0 + LONG_PRESS, 0.016, true, true, 1.0);
        let menu = h.menu.clone().expect("menu");
        assert_eq!(h.release(empty.x + 5.0, empty.y + 5.0, 1.0), Event::None);
        assert!(h.menu.is_some(), "lifting the finger that opened it keeps it");
        let (r, a) = menu.rows[1];
        h.press(r.x + 5.0, r.y + 5.0, t0, 1.0);
        assert_eq!(h.release(r.x + 5.0, r.y + 5.0, 1.0), Event::Menu(a));
        // "Widgets" opens the picker instead.
        h.press(empty.x + 5.0, empty.y + 5.0, t0, 1.0);
        h.tick(t0 + LONG_PRESS, 0.016, true, true, 1.0);
        let (r, a) = h.menu.clone().unwrap().rows[0];
        assert_eq!(a, MenuAction::Widgets);
        h.press(r.x + 5.0, r.y + 5.0, t0, 1.0);
        assert_eq!(h.release(r.x + 5.0, r.y + 5.0, 1.0), Event::None);
        assert!(h.picker.is_some());
    }
}
