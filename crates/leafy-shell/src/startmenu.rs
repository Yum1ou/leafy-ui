//! The other start menus, also usable as the tablet's app drawer:
//!
//! * `Letters` – Windows 10 in Material 3: a list under letters (a letter
//!   opens the board of letters to jump by) with pinned tiles beside it;
//! * `Groups` – the same with categories that unfold;
//! * `Pages` – macOS Launchpad: pages of icons to drag about, folders made by
//!   dropping one icon on another.
//!
//! Positions in, `Out` back; `Shell` acts on it. What was painted last
//! (`hits`) is what a press is checked against.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use leafy_core::{config::IconWeight, i18n::t, theme::Theme, Color};
use leafy_render::{
    scene::{Corners, Scene},
    text::{TextEngine, TextQuad},
    Rect,
};

use crate::{
    apps::{AppCategory, AppEntry, AppIndex},
    fonts,
    iconcache::IconCache,
    iconfont::{self, glyph},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Letters,
    Groups,
    Pages,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    None,
    Launch(usize),
    /// The app's menu, at this point.
    Menu(usize, f32, f32),
    /// The search field was tapped: a tablet wants its keyboard.
    Typing,
    Files,
    Settings,
    Power,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    App(usize),
    Letter,
    Jump(char),
    Group(usize),
    /// Place `.0` of the page or of the open folder.
    Spot(usize),
    Page(usize),
    Name,
    Search,
    /// The panel itself.
    Panel,
    Folder,
    Files,
    Settings,
    Power,
}

/// One icon of a page: an app, or a folder of them (`apps` are entry ids).
#[derive(Clone, Debug, PartialEq)]
struct Spot {
    folder: Option<String>,
    apps: Vec<String>,
}

impl Spot {
    fn app(id: &str) -> Spot {
        Spot { folder: None, apps: vec![id.to_string()] }
    }

    /// Tells the pictures apart while they glide.
    fn key(&self) -> String {
        let first = self.apps.first().map_or("", |s| s.as_str());
        if self.folder.is_some() { format!("\u{1}{first}") } else { first.to_string() }
    }
}

#[derive(Clone, Copy, Debug)]
struct Press {
    x: f32,
    y: f32,
    at: Instant,
    hit: Option<Hit>,
    rect: Rect,
    finger: bool,
    scroll: f32,
    /// Past the slop: scrolling the list, turning the page or pulling away.
    moved: Moved,
    /// The long press has shown the menu.
    held: bool,
    last: (f32, f32, Instant),
    v: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Moved {
    No,
    Along,
    Pull,
    /// Neither: only the click is off.
    Off,
}

/// An icon being carried.
#[derive(Clone, Debug)]
struct Carry {
    spot: Spot,
    x: f32,
    y: f32,
    /// The place kept free for it.
    gap: usize,
    /// Dropped now it joins this one.
    into: Option<usize>,
    hover: Option<(usize, Instant)>,
    edge: Option<Instant>,
    /// Still inside the open folder.
    inside: bool,
}

#[derive(Default)]
pub struct StartMenu {
    scroll: f32,
    velocity: f32,
    wheel_left: f32,
    max_scroll: f32,
    /// How far a tablet's sheet is pulled down.
    pub pull: f32,
    /// The board of letters is up.
    letters: bool,
    /// Where each letter starts in the list.
    tops: Vec<(char, f32)>,
    open: HashSet<usize>,
    grow: [f32; 10],
    /// The apps as listed, with their place in the list, for the arrow keys.
    listed: Vec<(usize, f32)>,
    selected: Option<usize>,

    pages: Vec<Vec<Spot>>,
    synced: Option<(u64, usize)>,
    page: usize,
    at: f32,
    folder: Option<usize>,
    unfolded: bool,
    folder_t: f32,
    name: Option<String>,
    carry: Option<Carry>,
    glide: HashMap<String, (f32, f32)>,
    settling: bool,

    pins: Option<Vec<String>>,
    pins_read: bool,

    press: Option<Press>,
    hits: Vec<(Rect, Hit)>,
    area: Rect,
    card: Rect,
    grid: (usize, usize),
    dt: f32,
}

const SLOP: f32 = 7.0;
const HOLD: Duration = Duration::from_millis(420);
const TILES: usize = 12;

pub fn category_icon(i: usize) -> char {
    match AppCategory::ALL[i.min(9)] {
        AppCategory::Internet => glyph::GLOBE,
        AppCategory::Media => glyph::MUSIC_NOTES,
        AppCategory::Games => glyph::GAME_CONTROLLER,
        AppCategory::Graphics => glyph::PALETTE,
        AppCategory::Office => glyph::CLIPBOARD,
        AppCategory::Development => glyph::TERMINAL,
        AppCategory::Utilities => glyph::SLIDERS,
        AppCategory::System => glyph::DESKTOP,
        AppCategory::Settings => glyph::GEAR,
        AppCategory::Other => glyph::SQUARES,
    }
}

pub fn group_of(e: &AppEntry) -> usize {
    let c = AppCategory::of(&e.categories);
    AppCategory::ALL.iter().position(|x| *x == c).unwrap_or(9)
}

/// The letter an app is listed under; digits and signs share `#`.
fn letter_of(name: &str) -> char {
    match name.trim().chars().next().and_then(|c| c.to_uppercase().next()) {
        Some(c) if c.is_alphabetic() => c,
        _ => '#',
    }
}

fn file(name: &str) -> PathBuf {
    leafy_core::paths::config_dir().join(name)
}

fn write_pages(pages: &[Vec<Spot>]) -> String {
    let mut out = String::new();
    for p in pages.iter().filter(|p| !p.is_empty()) {
        out.push_str("page\n");
        for s in p {
            match &s.folder {
                Some(n) => out.push_str(&format!("folder\t{}\t{}\n", n.replace(['\t', '\n'], " "), s.apps.join("\t"))),
                None => out.push_str(&format!("app\t{}\n", s.apps[0])),
            }
        }
    }
    out
}

fn read_pages(text: &str) -> Vec<Vec<Spot>> {
    let mut out: Vec<Vec<Spot>> = Vec::new();
    for line in text.lines() {
        let mut f = line.split('\t');
        let spot = match f.next() {
            Some("page") => {
                out.push(Vec::new());
                continue;
            }
            Some("app") => f.next().map(Spot::app),
            Some("folder") => f.next().map(|n| Spot { folder: Some(n.to_string()), apps: f.map(String::from).collect() }),
            _ => None,
        };
        if let Some(s) = spot.filter(|s| s.apps.iter().any(|a| !a.is_empty())) {
            if out.is_empty() {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().push(s);
        }
    }
    out
}

/// Folders of one are apps again, no page is over-full or empty.
fn tidy(pages: &mut Vec<Vec<Spot>>, cap: usize) {
    for s in pages.iter_mut().flatten() {
        if s.apps.len() == 1 {
            s.folder = None;
        }
    }
    let mut p = 0;
    while p < pages.len() {
        pages[p].retain(|s| !s.apps.is_empty());
        if pages[p].len() > cap {
            let more = pages[p].split_off(cap);
            if p + 1 == pages.len() {
                pages.push(Vec::new());
            }
            pages[p + 1].splice(0..0, more);
        }
        p += 1;
    }
    pages.retain(|p| !p.is_empty());
}

/// What the painter and the menu both need.
pub struct Ctx<'a> {
    pub look: Look,
    pub tablet: bool,
    pub query: &'a str,
    /// The search results.
    pub found: &'a [usize],
    pub apps: &'a AppIndex,
    pub theme: &'a Theme,
    pub weight: IconWeight,
    pub scale: f32,
}

/// Where the list styles stand on a desktop: over their button.
pub fn panel_rect(screen: Rect, top: f32, scale: f32, tiles: bool) -> Rect {
    use crate::pop::{anchor, place, Pop};
    let w = if tiles && screen.w > 860.0 * scale { 780.0 } else { 420.0 } * scale;
    let w = w.min(screen.w - 24.0 * scale);
    let h = (680.0 * scale).min(screen.bottom() - top - 90.0 * scale).max(200.0 * scale);
    let mid = anchor(Pop::Start).map_or(screen.x + screen.w * 0.5, |a| a.chip.x + a.chip.w * 0.5);
    let x = (mid - w * 0.5).min(screen.right() - 12.0 * scale - w).max(screen.x + 12.0 * scale);
    place(Pop::Start, Rect::new(x, screen.bottom() - 76.0 * scale - h, w, h), screen, scale)
}

impl StartMenu {
    /// A fresh menu; the arrangement and the unfolded categories stay.
    pub fn reset(&mut self) {
        *self = StartMenu {
            open: std::mem::take(&mut self.open),
            grow: self.grow,
            pages: std::mem::take(&mut self.pages),
            synced: self.synced,
            pins: self.pins.take(),
            pins_read: self.pins_read,
            ..Default::default()
        };
    }

    pub fn is_moving(&self) -> bool {
        let unfolding = self.grow.iter().enumerate().any(|(i, g)| *g != self.open.contains(&i) as u8 as f32);
        self.velocity != 0.0
            || self.wheel_left != 0.0
            || self.settling
            || unfolding
            || self.carry.is_some()
            || self.at != self.page as f32
            || self.folder_t != self.unfolded as u8 as f32
            || (self.press.is_none() && self.pull > 0.0)
            || self.press.is_some_and(|p| p.moved == Moved::No && !p.held)
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn is_naming(&self) -> bool {
        self.name.is_some()
    }

    // ---- the arrangement of the pages ----

    /// Follow the installed apps: gone ones leave, new ones come last.
    fn sync(&mut self, apps: &AppIndex, cap: usize) {
        let key = (apps.generation(), cap);
        if apps.entries.is_empty() || self.carry.is_some() || self.synced == Some(key) {
            return;
        }
        if self.synced.is_none() && !cfg!(test) {
            self.pages = read_pages(&std::fs::read_to_string(file("start-pages")).unwrap_or_default());
        }
        self.synced = Some(key);
        let here: HashSet<&str> = apps.shown().map(|(_, e)| e.id.as_str()).collect();
        let mut seen: HashSet<String> = HashSet::new();
        for s in self.pages.iter_mut().flatten() {
            s.apps.retain(|a| here.contains(a.as_str()) && seen.insert(a.clone()));
        }
        for (_, e) in apps.shown() {
            if seen.insert(e.id.clone()) {
                if self.pages.last().is_none_or(|p| p.len() >= cap) {
                    self.pages.push(Vec::new());
                }
                self.pages.last_mut().unwrap().push(Spot::app(&e.id));
            }
        }
        tidy(&mut self.pages, cap);
        self.page = self.page.min(self.pages.len().saturating_sub(1));
    }

    fn keep_pages(&mut self) {
        tidy(&mut self.pages, (self.grid.0 * self.grid.1).max(1));
        self.page = self.page.min(self.pages.len().saturating_sub(1));
        if !cfg!(test) {
            let _ = leafy_core::fsio::save(&file("start-pages"), write_pages(&self.pages).as_bytes());
        }
    }

    // ---- pinned tiles ----

    fn read_pins(&mut self) {
        if !std::mem::replace(&mut self.pins_read, true) && !cfg!(test) {
            self.pins = std::fs::read_to_string(file("start-pins")).ok().map(|t| t.lines().filter(|l| !l.is_empty()).map(String::from).collect());
        }
    }

    /// The tiles: what was pinned; until then, what is used most.
    fn tiles(&mut self, apps: &AppIndex) -> Vec<usize> {
        self.read_pins();
        match &self.pins {
            Some(p) => p.iter().filter_map(|id| apps.entries.iter().position(|e| e.id == *id && !e.hidden)).take(TILES).collect(),
            None => apps.by_use().into_iter().take(9).collect(),
        }
    }

    pub fn is_pinned(&mut self, app: usize, apps: &AppIndex) -> bool {
        self.tiles(apps).contains(&app)
    }

    pub fn toggle_pin(&mut self, app: usize, apps: &AppIndex) {
        let mut now = self.tiles(apps);
        match now.iter().position(|a| *a == app) {
            Some(i) => drop(now.remove(i)),
            None => {
                now.truncate(TILES - 1);
                now.push(app);
            }
        }
        let ids: Vec<String> = now.iter().filter_map(|a| apps.entries.get(*a)).map(|e| e.id.clone()).collect();
        if !cfg!(test) {
            let _ = leafy_core::fsio::save(&file("start-pins"), (ids.join("\n") + "\n").as_bytes());
        }
        self.pins = Some(ids);
    }

    // ---- input ----

    fn hit(&self, x: f32, y: f32) -> Option<(Rect, Hit)> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).copied()
    }

    /// The app under the pointer (for its menu).
    pub fn app_at(&self, x: f32, y: f32, apps: &AppIndex) -> Option<usize> {
        match self.hit(x, y)?.1 {
            Hit::App(a) => Some(a),
            Hit::Spot(i) => self.app_of(i, apps),
            _ => None,
        }
    }

    fn app_of(&self, i: usize, apps: &AppIndex) -> Option<usize> {
        let page = self.pages.get(self.page)?;
        let id = match self.folder.filter(|_| self.unfolded) {
            Some(f) => page.get(f)?.apps.get(i)?,
            None => page.get(i).filter(|s| s.folder.is_none())?.apps.first()?,
        };
        apps.entries.iter().position(|e| e.id == *id)
    }

    pub fn press(&mut self, x: f32, y: f32, finger: bool, now: Instant) -> Out {
        self.velocity = 0.0;
        self.wheel_left = 0.0;
        let hit = self.hit(x, y);
        if hit.map(|h| h.1) != Some(Hit::Name) {
            self.end_name();
        }
        let scroll = if self.area.is_empty() { 0.0 } else { self.scroll };
        self.press = Some(Press {
            x,
            y,
            at: now,
            hit: hit.map(|h| h.1),
            rect: hit.map_or(Rect::default(), |h| h.0),
            finger,
            scroll,
            moved: Moved::No,
            held: false,
            last: (x, y, now),
            v: (0.0, 0.0),
        });
        Out::None
    }

    /// `true`: the app's menu goes away, its icon is being carried.
    pub fn motion(&mut self, x: f32, y: f32, now: Instant, look: Look, scale: f32) -> bool {
        if self.carry.is_some() {
            self.carry_to(x, y, now, scale);
            return false;
        }
        let Some(mut p) = self.press else { return false };
        let dt = now.duration_since(p.last.2).as_secs_f32();
        if dt > 0.0005 {
            let k = if dt > 0.08 { 1.0 } else { 0.6 };
            p.v = (p.v.0 * (1.0 - k) + (x - p.last.0) / dt * k, p.v.1 * (1.0 - k) + (y - p.last.1) / dt * k);
            p.last = (x, y, now);
        }
        let (dx, dy) = (x - p.x, y - p.y);
        if p.moved == Moved::No && dx.hypot(dy) > SLOP * scale {
            let spot = match p.hit {
                Some(Hit::Spot(i)) if !p.finger || p.held => Some(i),
                _ => None,
            };
            if let Some(i) = spot {
                self.press = Some(p);
                self.lift(i, x, y);
                return p.held;
            }
            p.moved = match look {
                _ if p.held => Moved::Off,
                Look::Pages if dx.abs() > dy.abs() && !self.unfolded => Moved::Along,
                Look::Pages if dy > 0.0 && p.finger && !self.unfolded => Moved::Pull,
                Look::Pages => Moved::Off,
                _ if dy.abs() < dx.abs() => Moved::Off,
                _ if dy > 0.0 && p.finger && self.scroll <= 0.5 => Moved::Pull,
                _ if p.finger => Moved::Along,
                _ => Moved::Off,
            };
        }
        match (p.moved, look) {
            (Moved::Along, Look::Pages) => {
                let w = self.area.w.max(1.0);
                let last = self.pages.len().saturating_sub(1) as f32;
                let to = self.page as f32 - dx / w;
                // Past the first and the last page it gives a little.
                self.at = if to < 0.0 { to * 0.3 } else if to > last { last + (to - last) * 0.3 } else { to };
            }
            (Moved::Along, _) => self.scroll = (p.scroll - dy).clamp(0.0, self.max_scroll),
            (Moved::Pull, _) => self.pull = (dy - SLOP * scale).max(0.0),
            _ => {}
        }
        self.press = Some(p);
        false
    }

    pub fn release(&mut self, x: f32, y: f32, now: Instant, look: Look, tablet: bool, apps: &AppIndex, scale: f32) -> Out {
        self.motion(x, y, now, look, scale);
        let press = self.press.take();
        if self.carry.is_some() {
            self.drop_carried();
            return Out::None;
        }
        let Some(p) = press else { return Out::None };
        let v = if now.duration_since(p.last.2) > Duration::from_millis(80) { (0.0, 0.0) } else { p.v };
        match p.moved {
            Moved::Pull => {
                let away = tablet && (self.pull > self.area.h * 0.22 || v.1 > 1000.0 * scale);
                return if away { Out::Close } else { Out::None };
            }
            Moved::Along if look == Look::Pages => {
                let dx = x - p.x;
                if dx.abs() > self.area.w * 0.18 || v.0.abs() > 500.0 * scale {
                    self.turn(if dx < 0.0 { 1 } else { -1 });
                }
                return Out::None;
            }
            Moved::Along => {
                self.velocity = -v.1;
                return Out::None;
            }
            Moved::Off => return Out::None,
            Moved::No if p.held => return Out::None,
            Moved::No => {}
        }
        match p.hit {
            Some(Hit::App(a)) => Out::Launch(a),
            Some(Hit::Spot(i)) => match self.app_of(i, apps) {
                Some(a) => Out::Launch(a),
                None => {
                    self.folder = Some(i);
                    self.unfolded = true;
                    self.folder_t = 0.0;
                    Out::None
                }
            },
            Some(Hit::Letter) => {
                self.letters = !self.letters;
                Out::None
            }
            Some(Hit::Jump(c)) => {
                if let Some(t) = self.tops.iter().find(|t| t.0 == c) {
                    self.scroll = t.1.min(self.max_scroll);
                }
                self.letters = false;
                Out::None
            }
            Some(Hit::Group(g)) => {
                if !self.open.remove(&g) {
                    self.open.insert(g);
                }
                Out::None
            }
            Some(Hit::Page(n)) => {
                self.page = n;
                Out::None
            }
            Some(Hit::Name) => {
                if self.name.is_none() {
                    self.name = self.folder.and_then(|f| self.pages.get(self.page)?.get(f)?.folder.clone());
                }
                Out::Typing
            }
            Some(Hit::Search) => Out::Typing,
            Some(Hit::Files) => Out::Files,
            Some(Hit::Settings) => Out::Settings,
            Some(Hit::Power) => Out::Power,
            Some(Hit::Folder) => Out::None,
            Some(Hit::Panel) | None if self.letters => {
                self.letters = false;
                Out::None
            }
            _ if self.unfolded => {
                self.unfolded = false;
                Out::None
            }
            Some(Hit::Panel) => Out::None,
            None if tablet => Out::None,
            None => Out::Close,
        }
    }

    pub fn wheel(&mut self, notches: f32, look: Look, scale: f32) {
        if look != Look::Pages {
            self.velocity = 0.0;
            if notches.abs() < 0.99 {
                self.scroll = (self.scroll + notches * 72.0 * scale).clamp(0.0, self.max_scroll);
            } else {
                self.wheel_left += notches * 96.0 * scale;
            }
        }
    }

    /// To the next (1) or the previous page.
    pub fn turn(&mut self, by: i32) {
        if self.unfolded {
            return;
        }
        let last = self.pages.len().saturating_sub(1) as i32;
        self.page = (self.page as i32 + by).clamp(0, last.max(0)) as usize;
    }

    /// Escape or Back: `false` when there is nothing left to step out of.
    pub fn back(&mut self) -> bool {
        if self.carry.is_some() {
            self.drop_carried();
            self.press = None;
        } else if self.name.take().is_some() || std::mem::take(&mut self.letters) {
        } else if self.unfolded {
            self.unfolded = false;
        } else {
            return false;
        }
        true
    }

    /// The arrow keys go through the list; Enter's app is `chosen`.
    pub fn step(&mut self, by: i32) {
        if self.listed.is_empty() {
            return;
        }
        let last = self.listed.len() as i32 - 1;
        let i = self.selected.map_or(if by > 0 { 0 } else { last }, |i| (i as i32 + by).clamp(0, last) as usize as i32) as usize;
        self.selected = Some(i);
        let y = self.listed[i].1;
        let room = 140.0f32.min(self.area.h * 0.3);
        self.scroll = self.scroll.clamp((y - self.area.h + room).max(0.0), (y - room * 0.5).max(0.0)).clamp(0.0, self.max_scroll);
    }

    pub fn chosen(&self) -> Option<usize> {
        self.selected.and_then(|i| self.listed.get(i)).map(|a| a.0)
    }

    /// The query changed: from the top again.
    pub fn searched(&mut self) {
        self.scroll = 0.0;
        self.selected = None;
        self.letters = false;
        self.unfolded = false;
    }

    /// A key while a folder is being named.
    pub fn name_key(&mut self, c: Option<char>, backspace: bool, enter: bool) {
        let Some(n) = &mut self.name else { return };
        match c {
            _ if enter => self.end_name(),
            _ if backspace => drop(n.pop()),
            Some(c) if n.chars().count() < 40 => n.push(c),
            _ => {}
        }
    }

    fn end_name(&mut self) {
        let Some(n) = self.name.take() else { return };
        let n = n.trim().to_string();
        let page = self.page;
        if let Some(s) = self.folder.and_then(|f| self.pages.get_mut(page)?.get_mut(f)) {
            if !n.is_empty() && s.folder.as_ref().is_some_and(|o| *o != n) {
                s.folder = Some(n);
                self.keep_pages();
            }
        }
    }

    // ---- carrying ----

    fn lift(&mut self, i: usize, x: f32, y: f32) {
        let page = self.page;
        let Some(p) = self.pages.get_mut(page) else { return };
        let inside = self.unfolded;
        let spot = match self.folder.filter(|_| inside) {
            Some(f) => {
                let Some(apps) = p.get_mut(f).map(|s| &mut s.apps).filter(|a| i < a.len()) else { return };
                Spot::app(&apps.remove(i))
            }
            None if i < p.len() => p.remove(i),
            None => return,
        };
        self.carry = Some(Carry { spot, x, y, gap: i, into: None, hover: None, edge: None, inside });
    }

    fn places(&self) -> usize {
        let page = self.pages.get(self.page);
        match self.folder.filter(|_| self.carry.as_ref().is_some_and(|c| c.inside)) {
            Some(f) => page.and_then(|p| p.get(f)).map_or(0, |s| s.apps.len()),
            None => page.map_or(0, |p| p.len()),
        }
    }

    fn carry_to(&mut self, x: f32, y: f32, now: Instant, scale: f32) {
        let out = 24.0 * scale;
        let left_folder = !Rect::new(self.card.x - out, self.card.y - out, self.card.w + 2.0 * out, self.card.h + 2.0 * out).contains(x, y);
        let inside = self.carry.as_ref().is_some_and(|c| c.inside);
        if inside && left_folder {
            // Out of the folder, onto the page.
            self.unfolded = false;
            self.carry.as_mut().unwrap().inside = false;
            let n = self.places();
            self.carry.as_mut().unwrap().gap = n;
        }
        let (n, area) = (self.places(), self.area);
        let under = self.hits.iter().find_map(|(r, h)| match h {
            // While carrying, these are the places by number (the gap too).
            Hit::Spot(i) if r.contains(x, y) => Some((*r, *i)),
            _ => None,
        });
        let Some(c) = &mut self.carry else { return };
        (c.x, c.y) = (x, y);
        c.into = None;
        match under {
            Some((r, i)) => {
                let (ox, oy) = (x - r.x - r.w * 0.5, y - r.y - r.h * 0.42);
                let on = ox.abs().max(oy.abs()) < r.w.min(r.h) * 0.24;
                if on && !c.inside && c.spot.folder.is_none() {
                    c.into = Some(i);
                    c.hover = None;
                } else {
                    let to = if i >= c.gap { i + 1 } else { i };
                    if c.hover.is_none_or(|h| h.0 != to) {
                        c.hover = Some((to, now));
                    }
                }
            }
            None => {
                c.hover = None;
                // Below or behind the last one: at the end.
                if let Some((r, _)) = self.hits.iter().rev().find(|(_, h)| matches!(h, Hit::Spot(_))) {
                    if y > r.bottom() || (y > r.y && x > r.right() + r.w * 0.5) {
                        c.gap = n;
                    }
                }
            }
        }
        let edge = !c.inside && (x < area.x + 44.0 * scale || x > area.right() - 44.0 * scale);
        c.edge = if edge { c.edge.or(Some(now)) } else { None };
    }

    fn drop_carried(&mut self) {
        let Some(mut c) = self.carry.take() else { return };
        if let Some((to, _)) = c.hover {
            c.gap = to;
        }
        self.glide.insert(c.spot.key(), (c.x, c.y));
        let page = self.page;
        while self.pages.len() <= page {
            self.pages.push(Vec::new());
        }
        let p = &mut self.pages[page];
        if let (true, Some(s)) = (c.inside, self.folder.and_then(|f| p.get_mut(f))) {
            let at = c.gap.min(s.apps.len());
            s.apps.splice(at..at, c.spot.apps);
        } else if let Some(s) = c.into.and_then(|i| p.get_mut(i)) {
            if s.folder.is_none() {
                s.folder = Some(t("Folder").to_string());
            }
            s.apps.extend(c.spot.apps);
        } else {
            p.insert(c.gap.min(p.len()), c.spot);
        }
        if !c.inside {
            self.folder = None;
            self.folder_t = 0.0;
        }
        self.keep_pages();
    }

    /// Everything that moves by itself; a held finger opens the menu.
    pub fn tick(&mut self, now: Instant, dt: f32, animate: bool, scale: f32, apps: &AppIndex) -> Out {
        let dt = dt.clamp(0.0, 0.05);
        self.dt = if animate { dt } else { 1.0 };
        let ease = |v: f32, to: f32, k: f32| {
            let n = if animate { v + (to - v) * (1.0 - (-dt * k).exp()) } else { to };
            if (n - to).abs() < 0.002 { to } else { n }
        };
        if self.wheel_left != 0.0 {
            let d = if self.wheel_left.abs() < 0.5 || !animate { self.wheel_left } else { self.wheel_left * (1.0 - (-15.0 * dt).exp()) };
            self.wheel_left -= d;
            self.scroll += d;
        }
        if self.velocity != 0.0 {
            self.scroll += self.velocity * dt;
            self.velocity *= (-3.5 * dt).exp();
            if self.velocity.abs() < 30.0 * scale {
                self.velocity = 0.0;
            }
        }
        if self.scroll < 0.0 || self.scroll > self.max_scroll {
            self.scroll = self.scroll.clamp(0.0, self.max_scroll);
            self.velocity = 0.0;
            self.wheel_left = 0.0;
        }
        for i in 0..self.grow.len() {
            self.grow[i] = ease(self.grow[i], self.open.contains(&i) as u8 as f32, 16.0);
        }
        self.folder_t = ease(self.folder_t, self.unfolded as u8 as f32, 15.0);
        if self.press.is_none_or(|p| p.moved != Moved::Along) {
            self.at = ease(self.at, self.page as f32, 13.0);
        }
        if self.press.is_none() && self.pull > 0.0 {
            self.pull = ease(self.pull, 0.0, 18.0);
        }
        if let Some(c) = &mut self.carry {
            if let Some((to, at)) = c.hover {
                if now.duration_since(at) > Duration::from_millis(170) {
                    c.gap = to;
                    c.hover = None;
                }
            }
            if c.edge.is_some_and(|at| now.duration_since(at) > Duration::from_millis(650)) {
                c.edge = Some(now);
                let left = c.x < self.area.x + self.area.w * 0.5;
                if left && self.page > 0 {
                    self.page -= 1;
                } else if !left && (self.page + 1 < self.pages.len() || self.pages.last().is_some_and(|p| !p.is_empty())) {
                    self.page += 1;
                    if self.page == self.pages.len() {
                        self.pages.push(Vec::new());
                    }
                }
                self.folder = None;
                let n = self.places();
                self.carry.as_mut().unwrap().gap = n;
            }
        }
        if let Some(p) = self.press {
            if p.finger && !p.held && p.moved == Moved::No && self.carry.is_none() && now.duration_since(p.at) >= HOLD {
                self.press.as_mut().unwrap().held = true;
                if let Some(app) = self.app_at(p.x, p.y, apps) {
                    return Out::Menu(app, p.x, p.y.max(p.rect.y));
                }
            }
        }
        Out::None
    }

    // ---- painting ----

    /// `area` is the panel on a desktop, else the room under the status bar.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, ctx: &Ctx, area: Rect, pointer: Option<(f32, f32)>, icons: &mut IconCache, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene) {
        self.hits.clear();
        self.settling = false;
        let start = scene.cmds.len();
        let mut p = Painter { c: ctx, icons, text, quads, scene, pointer: pointer.filter(|_| self.press.is_none_or(|p| p.moved == Moved::No)) };
        if ctx.look == Look::Pages {
            self.paint_pages(&mut p, area);
        } else {
            self.paint_list(&mut p, area);
        }
        if self.pull > 0.0 {
            p.scene.transform_from(start, (0.0, 0.0), 1.0, 0.0, self.pull);
        }
    }

    fn paint_search(&mut self, p: &mut Painter, r: Rect) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        crate::pane(p.scene, p.c.theme, r, Corners::uniform(r.h * 0.5), roles.container_highest.with_alpha(0.62));
        let d = 20.0 * s;
        iconfont::draw(p.scene, p.text, Rect::new(r.x + 15.0 * s, r.y + (r.h - d) * 0.5, d, d), glyph::MAGNIFYING_GLASS, p.c.weight, roles.on_surface_variant);
        let (line, color) = if p.c.query.is_empty() { (t("Search apps"), roles.on_surface_variant) } else { (p.c.query, roles.on_surface) };
        let end = p.line(line, fonts::REGULAR, 15.0, r.x + 45.0 * s, r.y + r.h * 0.5, r.w - 65.0 * s, color, r);
        if !p.c.query.is_empty() {
            p.scene.push_solid(Rect::new(end + 2.0 * s, r.y + 12.0 * s, 2.0 * s, r.h - 24.0 * s), s, roles.primary);
        }
        self.hits.push((r, Hit::Search));
    }

    fn paint_list(&mut self, p: &mut Painter, area: Rect) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        let pad = 14.0 * s;
        let col;
        if p.c.tablet {
            // A tablet's sheet: only the list, in a column.
            let w = (640.0 * s).min(area.w - 32.0 * s);
            col = Rect::new(area.x + (area.w - w) * 0.5, area.y + 8.0 * s, w, area.h - 8.0 * s);
        } else {
            let r = 28.0 * s;
            p.scene.push_shadow_off(area, 10.0 * s, r, Color::BLACK.with_alpha(0.3), 26.0 * s);
            p.scene.push_glass(area, r, crate::panel_glass(p.c.theme, roles.container, 0.96));
            self.hits.push((area, Hit::Panel));
            // The rail: places to go, at the bottom as on Windows.
            let d = 44.0 * s;
            for (i, (ch, hit)) in [(glyph::POWER, Hit::Power), (glyph::GEAR, Hit::Settings), (glyph::FOLDER, Hit::Files)].into_iter().enumerate() {
                let b = Rect::new(area.x + pad, area.bottom() - pad - d - i as f32 * (d + 8.0 * s), d, d);
                p.button(b, ch, roles.on_surface);
                self.hits.push((b, hit));
            }
            let x = area.x + pad * 2.0 + d;
            let wide = area.w > 700.0 * s;
            let right = if wide { area.right() - 372.0 * s } else { area.right() - pad };
            col = Rect::new(x, area.y + pad, right - x, area.h - pad * 2.0);
            if wide {
                self.paint_tiles(p, Rect::new(right + 20.0 * s, area.y + pad, area.right() - pad - right - 20.0 * s, area.h - pad * 2.0));
            }
        }
        let field = Rect::new(col.x, col.y, col.w, 46.0 * s);
        self.paint_search(p, field);
        let list = Rect::new(col.x, field.bottom() + 12.0 * s, col.w, (col.bottom() - field.bottom() - 12.0 * s).max(1.0));
        self.area = list;
        self.listed.clear();
        self.tops.clear();

        let start = p.scene.cmds.len();
        let first_hit = self.hits.len();
        let (row, gap) = (50.0 * s, 2.0 * s);
        let mut y = 0.0;
        if !p.c.query.is_empty() {
            let found = p.c.found;
            for (i, a) in found.iter().enumerate() {
                self.row(p, *a, y, (i == 0, i + 1 == found.len()), 1.0);
                y += row + gap;
            }
        } else if p.c.look == Look::Groups {
            let mut groups: [Vec<usize>; 10] = Default::default();
            for (i, e) in p.c.apps.shown() {
                groups[group_of(e)].push(i);
            }
            let first = groups.iter().position(|g| !g.is_empty());
            let last = groups.iter().rposition(|g| !g.is_empty());
            for (g, all) in groups.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
                let grow = self.grow[g];
                let head = Rect::new(list.x, list.y + y - self.scroll, list.w, 58.0 * s);
                self.group_head(p, g, all.len(), head, (Some(g) == first, Some(g) == last && grow < 0.5));
                y += head.h + gap;
                if grow > 0.0 {
                    let room = all.len() as f32 * (row + gap);
                    let shift = room * (grow - 1.0);
                    for (i, a) in all.iter().enumerate() {
                        let at = y + i as f32 * (row + gap) + shift;
                        // Slides out from under its heading.
                        if at + row * 0.5 > y {
                            self.row(p, *a, at, (false, i + 1 == all.len() && Some(g) == last), ((at + row - y) / row).clamp(0.0, 1.0) * grow);
                        }
                    }
                    y += room * grow;
                }
            }
        } else {
            let mut i = 0;
            let apps = &p.c.apps.entries;
            let mut sorted: Vec<usize> = p.c.apps.shown().map(|e| e.0).collect();
            sorted.sort_by_key(|a| letter_of(&apps[*a].name) != '#');
            while i < sorted.len() {
                let c = letter_of(&apps[sorted[i]].name);
                let n = sorted[i..].iter().take_while(|a| letter_of(&apps[**a].name) == c).count();
                self.tops.push((c, y));
                let head = Rect::new(list.x, list.y + y - self.scroll, list.w, 36.0 * s);
                if head.bottom() > list.y && head.y < list.bottom() {
                    let hot = p.over(head) && list.contains(p.pointer.unwrap().0, p.pointer.unwrap().1);
                    if hot {
                        p.scene.push_solid(Rect::new(head.x, head.y + 2.0 * s, 44.0 * s, head.h - 4.0 * s), 16.0 * s, roles.on_surface.with_alpha(0.08));
                    }
                    p.line(&c.to_string(), fonts::MEDIUM, 15.0, head.x + 16.0 * s, head.y + head.h * 0.5, 60.0 * s, roles.primary, list);
                    self.hits.push((head, Hit::Letter));
                }
                y += head.h;
                for k in 0..n {
                    self.row(p, sorted[i + k], y, (k == 0, k + 1 == n), 1.0);
                    y += row + gap;
                }
                i += n;
            }
        }
        if y == 0.0 {
            p.line(t("No apps found"), fonts::REGULAR, 14.0, list.x + 16.0 * s, list.y + 30.0 * s, list.w, roles.on_surface_variant, list);
        }
        self.max_scroll = (y + 12.0 * s - list.h).max(0.0);
        p.scene.clip_from(start, list);
        for h in &mut self.hits[first_hit..] {
            h.0 = leafy_render::scene::intersect(h.0, list);
        }
        if self.letters {
            // On the menu's own glass, in the list's place.
            p.scene.fade_from(start, 0.0);
            self.paint_letters(p, list);
        }
    }

    /// One app of the list; the outer corners of its card are the big ones.
    fn row(&mut self, p: &mut Painter, app: usize, y: f32, (first, last): (bool, bool), alpha: f32) {
        let (s, roles, list) = (p.c.scale, &p.c.theme.roles, self.area);
        self.listed.push((app, y));
        let r = Rect::new(list.x, list.y + y - self.scroll, list.w, 50.0 * s);
        let Some(e) = p.c.apps.entries.get(app).filter(|_| r.bottom() > list.y && r.y < list.bottom()) else { return };
        let start = p.scene.cmds.len();
        let (big, small) = (18.0 * s, 5.0 * s);
        let (a, b) = (if first { big } else { small }, if last { big } else { small });
        let picked = self.selected.is_some_and(|i| i + 1 == self.listed.len());
        let held = self.press.is_some_and(|q| q.hit == Some(Hit::App(app)) && q.moved == Moved::No);
        let hot = p.over(r) && list.contains(p.pointer.unwrap().0, p.pointer.unwrap().1);
        let mut fill = roles.container_low.with_alpha(0.5);
        if picked || held || hot {
            fill = roles.surface.mix(roles.primary, if picked || held { 0.34 } else { 0.18 }).with_alpha(0.7);
        }
        crate::pane(p.scene, p.c.theme, r, Corners { tl: a, tr: a, bl: b, br: b }, fill);
        let d = 34.0 * s;
        crate::shell::paint_app_icon(Rect::new(r.x + 10.0 * s, r.y + (r.h - d) * 0.5, d, d), e, p.icons, p.c.theme, p.text, p.scene);
        p.line(&e.name, fonts::REGULAR, 14.0, r.x + 56.0 * s, r.y + r.h * 0.5, r.w - 68.0 * s, roles.on_surface, list);
        if alpha < 0.999 {
            p.scene.fade_from(start, alpha);
        }
        self.hits.push((r, Hit::App(app)));
    }

    fn group_head(&mut self, p: &mut Painter, g: usize, n: usize, r: Rect, (first, last): (bool, bool)) {
        let (s, roles, list) = (p.c.scale, &p.c.theme.roles, self.area);
        if r.bottom() < list.y || r.y > list.bottom() {
            return;
        }
        let open = self.grow[g];
        let (big, small) = (18.0 * s, 5.0 * s);
        let (a, b) = (if first { big } else { small }, if last { big } else { small });
        let hot = p.over(r) && list.contains(p.pointer.unwrap().0, p.pointer.unwrap().1);
        let fill = roles.surface.mix(roles.on_surface, if hot { 0.2 } else { 0.12 }).with_alpha(0.62);
        crate::pane(p.scene, p.c.theme, r, Corners { tl: a, tr: a, bl: b, br: b }, fill);
        let d = 38.0 * s;
        let disc = Rect::new(r.x + 10.0 * s, r.y + (r.h - d) * 0.5, d, d);
        // Unfolded = active: filled, corners at 0.3 of the height.
        crate::pane(p.scene, p.c.theme, disc, Corners::uniform(d * (0.5 - 0.2 * open)), roles.on_surface.with_alpha(0.12).mix(roles.primary, open));
        let i = 20.0 * s;
        iconfont::draw_part(p.scene, p.text, Rect::new(disc.x + (d - i) * 0.5, disc.y + (d - i) * 0.5, i, i), category_icon(g), p.c.weight, roles.on_surface.mix(roles.on_primary, open), list);
        p.line(t(AppCategory::ALL[g].label()), fonts::MEDIUM, 15.0, disc.right() + 14.0 * s, r.y + r.h * 0.5, r.w - 130.0 * s, roles.on_surface, list);
        let c = 16.0 * s;
        let n = n.to_string();
        let w = p.text.measure(&n, fonts::REGULAR, 13.0 * s);
        p.line(&n, fonts::REGULAR, 13.0, r.right() - 46.0 * s - w, r.y + r.h * 0.5, w + s, roles.on_surface_variant, list);
        let ch = if self.open.contains(&g) { glyph::CARET_DOWN } else { glyph::CARET_RIGHT };
        iconfont::draw_part(p.scene, p.text, Rect::new(r.right() - 32.0 * s, r.y + (r.h - c) * 0.5, c, c), ch, IconWeight::Bold, roles.on_surface_variant, list);
        self.hits.push((r, Hit::Group(g)));
    }

    /// Every letter there is, to jump by.
    fn paint_letters(&mut self, p: &mut Painter, list: Rect) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        self.hits.push((list, Hit::Panel));
        let (d, gap) = (48.0 * s, 8.0 * s);
        let cols = (((list.w - 16.0 * s + gap) / (d + gap)) as usize).max(1);
        let rows = self.tops.len().div_ceil(cols) as f32;
        let step = (d + gap).min((list.h - 16.0 * s) / rows.max(1.0));
        let x0 = list.x + (list.w - cols as f32 * (d + gap) + gap) * 0.5;
        for (i, (c, _)) in self.tops.iter().enumerate() {
            let r = Rect::new(x0 + (i % cols) as f32 * (d + gap), list.y + 8.0 * s + (i / cols) as f32 * step, d, (step - gap).max(18.0 * s));
            let hot = p.over(r);
            crate::pane(p.scene, p.c.theme, r, Corners::uniform(r.h * 0.5), if hot { roles.primary.with_alpha(0.4) } else { roles.on_surface.with_alpha(0.1) });
            p.centred(&c.to_string(), fonts::MEDIUM, 16.0, r.x + r.w * 0.5, r.y + r.h * 0.5, r.w, roles.on_surface);
            self.hits.push((r, Hit::Jump(*c)));
        }
    }

    fn paint_tiles(&mut self, p: &mut Painter, area: Rect) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        let head = if { self.read_pins(); self.pins.is_some() } { "Pinned" } else { "Used most" };
        p.line(t(head), fonts::MEDIUM, 15.0, area.x + 6.0 * s, area.y + 23.0 * s, area.w, roles.on_surface, area);
        let gap = 8.0 * s;
        let w = (area.w - gap * 2.0) / 3.0;
        let h = (w * 1.04).min((area.h - 46.0 * s - gap * 3.0) / 4.0);
        for (i, a) in self.tiles(p.c.apps).into_iter().enumerate() {
            let Some(e) = p.c.apps.entries.get(a) else { continue };
            let r = Rect::new(area.x + (i % 3) as f32 * (w + gap), area.y + 46.0 * s + (i / 3) as f32 * (h + gap), w, h);
            let held = self.press.is_some_and(|q| q.moved == Moved::No && q.rect == r);
            let fill = if p.over(r) || held { roles.surface.mix(roles.primary, 0.2).with_alpha(0.7) } else { roles.container_low.with_alpha(0.5) };
            crate::pane(p.scene, p.c.theme, r, Corners::uniform(22.0 * s), fill);
            let k = if held { 0.92 } else { 1.0 };
            let d = (h * 0.5).min(52.0 * s) * k;
            crate::shell::paint_app_icon(Rect::new(r.x + (w - d) * 0.5, r.y + h * 0.42 - d * 0.5, d, d), e, p.icons, p.c.theme, p.text, p.scene);
            p.centred(&e.name, fonts::REGULAR, 12.0, r.x + w * 0.5, r.bottom() - 18.0 * s, w - 14.0 * s, roles.on_surface);
            self.hits.push((r, Hit::App(a)));
        }
    }

    fn paint_pages(&mut self, p: &mut Painter, area: Rect) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        let field_w = (320.0 * s).min(area.w - 32.0 * s);
        let field = Rect::new(area.x + (area.w - field_w) * 0.5, area.y + 14.0 * s, field_w, 44.0 * s);
        self.paint_search(p, field);
        let side = (area.w * 0.07).clamp(16.0 * s, 150.0 * s);
        let grid = Rect::new(area.x, field.bottom() + 18.0 * s, area.w, (area.bottom() - field.bottom() - 62.0 * s).max(1.0));
        let inner = (area.w - side * 2.0).min(1400.0 * s);
        let (max_c, max_r) = if area.w >= area.h { (7, 5) } else { (5, 7) };
        let cols = ((inner / (104.0 * s)) as usize).clamp(3, max_c);
        let rows = ((grid.h / (112.0 * s)) as usize).clamp(1, max_r);
        self.area = grid;
        self.grid = (cols, rows);
        self.sync(p.c.apps, cols * rows);
        let (cw, ch) = (inner / cols as f32, (grid.h / rows as f32).min(190.0 * s));
        let (x0, y0) = (area.x + (area.w - inner) * 0.5, grid.y + (grid.h - ch * rows as f32) * 0.5);
        let icon = (ch - 40.0 * s).min(cw * 0.66).clamp(40.0 * s, 88.0 * s);
        let cell = move |i: usize| Rect::new(x0 + (i % cols) as f32 * cw, y0 + (i / cols) as f32 * ch, cw, ch);
        self.listed.clear();

        if !p.c.query.is_empty() {
            for (i, a) in p.c.found.iter().take(cols * rows).enumerate() {
                let Some(e) = p.c.apps.entries.get(*a) else { continue };
                self.listed.push((*a, 0.0));
                let r = cell(i);
                if self.selected.unwrap_or(0) == i {
                    p.scene.push_solid(Rect::new(r.x + (cw - icon) * 0.5 - 14.0 * s, r.y + 2.0 * s, icon + 28.0 * s, icon + 40.0 * s), 24.0 * s, roles.on_surface.with_alpha(0.1));
                }
                p.app(e, r, icon, 1.0);
                self.hits.push((r, Hit::App(*a)));
            }
            if p.c.found.is_empty() {
                p.centred(t("No apps found"), fonts::REGULAR, 15.0, area.x + area.w * 0.5, grid.y + 60.0 * s, area.w, roles.on_surface_variant);
            }
            return;
        }

        let by_id: HashMap<&str, usize> = p.c.apps.entries.iter().enumerate().map(|(i, e)| (e.id.as_str(), i)).collect();
        let entry = |id: &String| by_id.get(id.as_str()).and_then(|i| p.c.apps.entries.get(*i));
        let k = 1.0 - (-self.dt * 16.0).exp();
        let start = p.scene.cmds.len();
        let gap = self.carry.as_ref().filter(|c| !c.inside).map(|c| c.gap);
        let into = self.carry.as_ref().and_then(|c| c.into);
        let mut glide = std::mem::take(&mut self.glide);
        let mut from = None;
        for (n, page) in self.pages.iter().enumerate() {
            let off = (n as f32 - self.at) * area.w;
            if off.abs() >= area.w {
                continue;
            }
            for (i, spot) in page.iter().enumerate() {
                let here = n == self.page;
                let place = if here && gap.is_some_and(|g| i >= g) { i + 1 } else { i };
                let to = cell(place);
                let at = glide_to(&mut glide, spot.key(), (to.x, to.y), k, &mut self.settling);
                let r = Rect::new(at.0 + off, at.1, cw, ch);
                let tile = Rect::new(r.x + (cw - icon) * 0.5, r.y + 8.0 * s, icon, icon);
                if here && self.folder == Some(i) {
                    from = Some(tile);
                }
                let held = here && !self.unfolded && self.press.is_some_and(|q| q.hit == Some(Hit::Spot(i)) && q.moved == Moved::No) && self.carry.is_none();
                let target = here && into == Some(i);
                if target {
                    p.scene.push_solid(Rect::new(tile.x - 9.0 * s, tile.y - 9.0 * s, icon + 18.0 * s, icon + 18.0 * s), icon * 0.34, roles.primary.with_alpha(0.4));
                }
                match &spot.folder {
                    Some(name) => p.folder(name, spot.apps.iter().filter_map(entry).take(9), tile, r, if held { 0.93 } else { 1.0 }),
                    None => {
                        if let Some(e) = spot.apps.first().and_then(entry) {
                            p.app(e, r, icon, if held { 0.93 } else if target { 0.84 } else { 1.0 });
                        }
                    }
                }
                if here {
                    // Where it will be, not where it is gliding.
                    self.hits.push((to, Hit::Spot(i)));
                }
            }
        }
        self.glide = glide;
        // The dots.
        if self.pages.len() > 1 {
            let (d, long, g) = (9.0 * s, 24.0 * s, 8.0 * s);
            let mut x = area.x + (area.w - (self.pages.len() - 1) as f32 * (d + g) - long) * 0.5;
            for i in 0..self.pages.len() {
                let on = (1.0 - (self.at - i as f32).abs()).clamp(0.0, 1.0);
                let r = Rect::new(x, area.bottom() - 28.0 * s, d + (long - d) * on, d);
                p.scene.push_solid(r, d * 0.5, roles.on_surface.with_alpha(0.3).mix(roles.primary, on));
                self.hits.push((Rect::new(r.x - g * 0.5, r.y - 12.0 * s, r.w + g, d + 24.0 * s), Hit::Page(i)));
                x += r.w + g;
            }
        }
        if self.folder_t > 0.0 {
            p.scene.fade_from(start, 1.0 - 0.8 * self.folder_t);
            self.paint_folder(p, area, from.unwrap_or_default(), &by_id);
        }
        if let Some(c) = &self.carry {
            let r = Rect::new(c.x - cw * 0.5, c.y - 8.0 * s - icon * 0.5, cw, ch);
            let tile = Rect::new(c.x - icon * 0.5, c.y - icon * 0.5, icon, icon);
            match &c.spot.folder {
                Some(_) => p.folder("", c.spot.apps.iter().filter_map(entry).take(9), tile, r, 1.08),
                None => {
                    if let Some(e) = c.spot.apps.first().and_then(entry) {
                        crate::shell::paint_app_icon(grown(tile, if c.into.is_some() { 0.8 } else { 1.08 }), e, p.icons, p.c.theme, p.text, p.scene);
                    }
                }
            }
        }
    }

    fn paint_folder(&mut self, p: &mut Painter, area: Rect, from: Rect, by_id: &HashMap<&str, usize>) {
        let (s, roles) = (p.c.scale, &p.c.theme.roles);
        let Some(spot) = self.folder.and_then(|f| self.pages.get(self.page)?.get(f)).cloned() else { return };
        let gap = self.carry.as_ref().filter(|c| c.inside).map(|c| c.gap);
        let n = spot.apps.len() + gap.is_some() as usize;
        let cols = if n <= 12 { 4 } else if n <= 20 { 5 } else { 6 };
        let cols = cols.min(((area.w - 60.0 * s) / (92.0 * s)) as usize).max(2);
        let rows = n.div_ceil(cols).max(2);
        let ch = (116.0 * s).min((area.h - 150.0 * s) / rows as f32);
        let cw = (124.0 * s).min((area.w - 60.0 * s) / cols as f32);
        let (pad, head) = (18.0 * s, 62.0 * s);
        let (w, h) = (cw * cols as f32 + pad * 2.0, head + ch * rows as f32 + pad);
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        self.card = card;
        let f = self.folder_t;
        let from = if from.is_empty() { grown(card, 0.8) } else { from };
        let now = crate::morph::rect(from, card, f);
        let all = p.scene.cmds.len();
        let radius = crate::morph::radius(from.w * 0.28, 34.0 * s, f);
        crate::pane(p.scene, p.c.theme, now, Corners::uniform(radius), roles.container_low.with_alpha(0.55 + 0.37 * f));
        let start = p.scene.cmds.len();
        let naming = self.name.clone();
        let name = naming.as_deref().or(spot.folder.as_deref()).unwrap_or(t("Folder"));
        let field = Rect::new(card.x + pad, card.y + 12.0 * s, w - pad * 2.0, 42.0 * s);
        if naming.is_some() || p.over(field) {
            crate::pane(p.scene, p.c.theme, field, Corners::uniform(if naming.is_some() { field.h * 0.3 } else { field.h * 0.5 }), roles.on_surface.with_alpha(0.08));
        }
        let end = p.centred(name, fonts::MEDIUM, 19.0, card.x + w * 0.5, field.y + field.h * 0.5, field.w - 24.0 * s, roles.on_surface);
        if naming.is_some() {
            p.scene.push_solid(Rect::new(end + 2.0 * s, field.y + 10.0 * s, 2.0 * s, field.h - 20.0 * s), s, roles.primary);
        }
        if self.unfolded {
            self.hits.retain(|h| h.1 == Hit::Search);
            self.hits.push((card, Hit::Folder));
            self.hits.push((field, Hit::Name));
        }
        let icon = (ch - 42.0 * s).clamp(24.0 * s, 66.0 * s);
        let k = 1.0 - (-self.dt * 16.0).exp();
        let mut glide = std::mem::take(&mut self.glide);
        for (i, id) in spot.apps.iter().enumerate() {
            let Some(e) = by_id.get(id.as_str()).and_then(|i| p.c.apps.entries.get(*i)) else { continue };
            let place = if gap.is_some_and(|g| i >= g) { i + 1 } else { i };
            let to = Rect::new(card.x + pad + (place % cols) as f32 * cw, card.y + head + (place / cols) as f32 * ch, cw, ch);
            let at = glide_to(&mut glide, format!("\u{2}{id}"), (to.x, to.y), k, &mut self.settling);
            let held = self.press.is_some_and(|q| q.hit == Some(Hit::Spot(i)) && q.moved == Moved::No) && self.unfolded;
            p.app(e, Rect::new(at.0, at.1, cw, ch), icon, if held { 0.93 } else { 1.0 });
            if self.unfolded {
                self.hits.push((to, Hit::Spot(i)));
            }
        }
        self.glide = glide;
        if f < 0.999 {
            crate::morph::apply_content(p.scene, start, from, card, f);
            p.scene.fade_from(all, (f / 0.3).min(1.0));
        }
    }
}

/// One step from where `key` was drawn last to where it belongs.
fn glide_to(all: &mut HashMap<String, (f32, f32)>, key: String, to: (f32, f32), k: f32, settling: &mut bool) -> (f32, f32) {
    let at = all.entry(key).or_insert(to);
    let step = |a: f32, b: f32| if (b - a).abs() < 0.4 { b } else { a + (b - a) * k };
    *at = (step(at.0, to.0), step(at.1, to.1));
    *settling |= *at != to;
    *at
}

/// `r` made `k` times as big about its middle.
fn grown(r: Rect, k: f32) -> Rect {
    Rect::new(r.x + r.w * (1.0 - k) * 0.5, r.y + r.h * (1.0 - k) * 0.5, r.w * k, r.h * k)
}

struct Painter<'a> {
    c: &'a Ctx<'a>,
    icons: &'a mut IconCache,
    text: &'a mut TextEngine,
    quads: &'a mut Vec<TextQuad>,
    scene: &'a mut Scene,
    pointer: Option<(f32, f32)>,
}

impl Painter<'_> {
    fn over(&self, r: Rect) -> bool {
        self.pointer.is_some_and(|(x, y)| r.contains(x, y))
    }

    /// Text with its middle at `mid`, cut to `max`; returns where it ends.
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, s: &str, font: u8, px: f32, x: f32, mid: f32, max: f32, color: Color, clip: Rect) -> f32 {
        let px = px * self.c.scale;
        let s = self.text.fit(s, font, px, max);
        self.quads.clear();
        let end = self.text.layout(&s, font, px, x, mid + px * 0.36, color, self.quads);
        self.scene.push_text(self.quads, Some(clip));
        end
    }

    #[allow(clippy::too_many_arguments)]
    fn centred(&mut self, s: &str, font: u8, px: f32, x: f32, mid: f32, max: f32, color: Color) -> f32 {
        let big = px * self.c.scale;
        let s = self.text.fit(s, font, big, max);
        let w = self.text.measure(&s, font, big);
        self.quads.clear();
        let end = self.text.layout(&s, font, big, x - w * 0.5, mid + big * 0.36, color, self.quads);
        self.scene.push_text(self.quads, None);
        end
    }

    fn button(&mut self, r: Rect, ch: char, color: Color) {
        let fill = color.with_alpha(if self.over(r) { 0.18 } else { 0.1 });
        crate::pane(self.scene, self.c.theme, r, Corners::uniform(r.h * 0.5), fill);
        let d = 20.0 * self.c.scale;
        iconfont::draw(self.scene, self.text, Rect::new(r.x + (r.w - d) * 0.5, r.y + (r.h - d) * 0.5, d, d), ch, self.c.weight, color);
    }

    /// An icon with its name, in cell `r`.
    fn app(&mut self, e: &AppEntry, r: Rect, icon: f32, k: f32) {
        let s = self.c.scale;
        let tile = Rect::new(r.x + (r.w - icon) * 0.5, r.y + 8.0 * s, icon, icon);
        crate::shell::paint_app_icon(grown(tile, k), e, self.icons, self.c.theme, self.text, self.scene);
        self.centred(&e.name, fonts::REGULAR, 13.0, r.x + r.w * 0.5, tile.bottom() + 17.0 * s, r.w - 10.0 * s, self.c.theme.roles.on_surface);
    }

    fn folder<'e>(&mut self, name: &str, apps: impl Iterator<Item = &'e AppEntry>, tile: Rect, r: Rect, k: f32) {
        let s = self.c.scale;
        let b = grown(tile, k);
        crate::pane(self.scene, self.c.theme, b, Corners::uniform(b.w * 0.28), self.c.theme.roles.on_surface.with_alpha(0.16));
        let (pad, gap) = (b.w * 0.13, b.w * 0.05);
        let d = (b.w - pad * 2.0 - gap * 2.0) / 3.0;
        for (i, e) in apps.enumerate() {
            let q = Rect::new(b.x + pad + (i % 3) as f32 * (d + gap), b.y + pad + (i / 3) as f32 * (d + gap), d, d);
            crate::shell::paint_app_icon(q, e, self.icons, self.c.theme, self.text, self.scene);
        }
        self.centred(name, fonts::REGULAR, 13.0, r.x + r.w * 0.5, tile.bottom() + 17.0 * s, r.w - 10.0 * s, self.c.theme.roles.on_surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(names: &[&str]) -> AppIndex {
        let mut a = AppIndex::new(Vec::new());
        a.set_entries(
            names
                .iter()
                .map(|n| AppEntry { id: n.to_lowercase(), name: n.to_string(), exec: n.to_string(), icon: String::new(), terminal: false, categories: vec!["Game".into()], hidden: false })
                .collect(),
        );
        a
    }

    fn draw(m: &mut StartMenu, apps: &AppIndex, look: Look, query: &str) {
        let (mut text, mut quads, mut scene, mut icons) = (TextEngine::new(1024), Vec::new(), Scene::new(), IconCache::default());
        scene.clear(1280.0, 800.0);
        let theme = Theme::from_seed(leafy_core::Color::rgb(80, 140, 255), leafy_core::color::Mode::Dark, leafy_core::color::Variant::Expressive);
        let c = Ctx { look, tablet: false, query, found: &[], apps, theme: &theme, weight: IconWeight::Bold, scale: 1.0 };
        m.tick(Instant::now(), 0.05, false, 1.0, apps);
        m.paint(&c, Rect::new(0.0, 0.0, 1280.0, 800.0), None, &mut icons, &mut text, &mut quads, &mut scene);
    }

    fn mid(m: &StartMenu, h: Hit) -> (f32, f32) {
        let r = m.hits.iter().find(|x| x.1 == h).unwrap_or_else(|| panic!("{h:?}")).0;
        (r.x + r.w * 0.5, r.y + r.h * 0.42)
    }

    fn click(m: &mut StartMenu, apps: &AppIndex, look: Look, h: Hit) -> Out {
        let (x, y) = mid(m, h);
        m.press(x, y, false, Instant::now());
        let out = m.release(x, y, Instant::now(), look, false, apps, 1.0);
        draw(m, apps, look, "");
        out
    }

    #[test]
    fn pages_survive_being_written_and_never_overflow() {
        let mut pages = vec![vec![Spot::app("a"), Spot { folder: Some("Gry i\tzabawy".into()), apps: vec!["b".into(), "c".into()] }], vec![], vec![Spot::app("d")]];
        let back = read_pages(&write_pages(&pages));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0][1].folder.as_deref(), Some("Gry i zabawy"));
        assert_eq!(back[0][1].apps, ["b", "c"]);
        tidy(&mut pages, 1);
        assert_eq!(pages.len(), 3);
        assert!(read_pages("bzdura\n\t\napp\t\n").is_empty());
    }

    #[test]
    fn icons_are_arranged_and_put_in_folders() {
        let apps = index(&["A", "B", "C", "D"]);
        let mut m = StartMenu::default();
        draw(&mut m, &apps, Look::Pages, "");
        // B dropped on D: a folder.
        let (from, to) = (mid(&m, Hit::Spot(1)), mid(&m, Hit::Spot(3)));
        m.press(from.0, from.1, false, Instant::now());
        m.motion(from.0 + 20.0, from.1, Instant::now(), Look::Pages, 1.0);
        draw(&mut m, &apps, Look::Pages, "");
        m.motion(to.0, to.1, Instant::now(), Look::Pages, 1.0);
        assert_eq!(m.release(to.0, to.1, Instant::now(), Look::Pages, false, &apps, 1.0), Out::None);
        let keys: Vec<_> = m.pages[0].iter().map(|s| s.apps.join("+")).collect();
        assert_eq!(keys, ["a", "c", "d+b"]);
        draw(&mut m, &apps, Look::Pages, "");
        // Opened, named, one app started from it.
        assert_eq!(click(&mut m, &apps, Look::Pages, Hit::Spot(2)), Out::None);
        assert_eq!(click(&mut m, &apps, Look::Pages, Hit::Name), Out::Typing);
        m.name_key(None, true, false);
        m.name_key(Some('y'), false, false);
        m.name_key(None, false, true);
        assert_eq!(m.pages[0][2].folder.as_deref(), Some("Foldey"));
        assert_eq!(click(&mut m, &apps, Look::Pages, Hit::Spot(1)), Out::Launch(1));
        // Carried out of it: the folder of one is an app again.
        let from = mid(&m, Hit::Spot(1));
        m.press(from.0, from.1, false, Instant::now());
        m.motion(from.0 + 20.0, from.1, Instant::now(), Look::Pages, 1.0);
        m.motion(30.0, 700.0, Instant::now(), Look::Pages, 1.0);
        draw(&mut m, &apps, Look::Pages, "");
        m.release(30.0, 700.0, Instant::now(), Look::Pages, false, &apps, 1.0);
        let keys: Vec<_> = m.pages[0].iter().map(|s| (s.apps.join("+"), s.folder.is_some())).collect();
        assert_eq!(keys, [("a".to_string(), false), ("c".into(), false), ("d".into(), false), ("b".into(), false)]);
    }

    #[test]
    fn an_installed_app_comes_last_and_a_removed_one_leaves() {
        let mut m = StartMenu::default();
        draw(&mut m, &index(&["A", "B", "C"]), Look::Pages, "");
        m.pages[0].reverse();
        let mut apps = index(&["A", "C", "Ab"]);
        apps.set_entries(apps.entries.clone());
        draw(&mut m, &apps, Look::Pages, "");
        assert_eq!(m.pages[0].iter().map(|s| s.key()).collect::<Vec<_>>(), ["c", "a", "ab"]);
    }

    #[test]
    fn the_lists_unfold_jump_and_launch() {
        let apps = index(&["7zip", "Alacritty", "Zed", "Ładny"]);
        let mut m = StartMenu::default();
        draw(&mut m, &apps, Look::Letters, "");
        assert_eq!(m.tops.iter().map(|t| t.0).collect::<Vec<_>>(), ['#', 'A', 'Z', 'Ł']);
        assert_eq!(click(&mut m, &apps, Look::Letters, Hit::Letter), Out::None);
        assert_eq!(click(&mut m, &apps, Look::Letters, Hit::Jump('Z')), Out::None);
        assert!(!m.letters);
        m.step(1);
        assert_eq!(m.chosen(), Some(0));
        let mut m = StartMenu::default();
        draw(&mut m, &apps, Look::Groups, "");
        assert!(m.listed.is_empty());
        click(&mut m, &apps, Look::Groups, Hit::Group(2));
        assert_eq!(m.listed.len(), 4);
        m.press(-5.0, -5.0, false, Instant::now());
        assert_eq!(m.release(-5.0, -5.0, Instant::now(), Look::Groups, false, &apps, 1.0), Out::Close);
    }

    #[test]
    fn a_held_finger_opens_the_menu_and_a_swipe_turns_the_page() {
        let names: Vec<String> = (0..50).map(|i| format!("App {i:02}")).collect();
        let apps = index(&names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let mut m = StartMenu::default();
        draw(&mut m, &apps, Look::Pages, "");
        assert_eq!(m.pages.iter().map(|p| p.len()).collect::<Vec<_>>(), [35, 15]);
        let (x, y) = mid(&m, Hit::Spot(3));
        let t0 = Instant::now();
        m.press(x, y, true, t0);
        assert_eq!(m.tick(t0 + HOLD, 0.01, true, 1.0, &apps), Out::Menu(3, x, y));
        assert!(m.motion(x + 30.0, y, t0 + HOLD, Look::Pages, 1.0), "the menu gives way to carrying");
        m.release(x + 30.0, y, t0 + HOLD, Look::Pages, true, &apps, 1.0);
        draw(&mut m, &apps, Look::Pages, "");
        m.press(x, y, true, t0);
        m.motion(x - 300.0, y, t0 + Duration::from_millis(60), Look::Pages, 1.0);
        m.release(x - 300.0, y, t0 + Duration::from_millis(70), Look::Pages, true, &apps, 1.0);
        assert_eq!(m.page, 1);
        assert!(m.back() == false);
    }
}
