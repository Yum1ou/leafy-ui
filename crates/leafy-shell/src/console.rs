//! The console screen: everything a gamepad needs, over the whole screen,
//! in the shape of a console the user likes (`LAYOUTS`).
//!
//! What it shows is the same for every shape: categories of items (`build`).
//! A shape is only where they stand (`place`), how the D-pad walks over them
//! (`nav`) and how they are drawn (`paint`). Clicks land on the rectangles of
//! the last frame (`hits`), so mouse, finger and pad always agree.

use crate::apps::{AppCategory, AppIndex};
use crate::cc::Kind;
use crate::fonts::{BOLD, MEDIUM, REGULAR};
use crate::gamepad::Dir;
use crate::iconcache::IconCache;
use crate::iconfont::{self, glyph};
use crate::power::PowerAction;
use leafy_core::config::IconWeight;
use leafy_core::i18n::t;
use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_render::{Color, Corners, Image, Rect, Scene, TextEngine, TextQuad, Theme};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const LAYOUTS: [(&str, &str); 7] = [
    ("xmb", "XMB (PlayStation 3)"),
    ("ps5", "PlayStation 5"),
    ("switch", "Nintendo Switch"),
    ("wii", "Nintendo Wii"),
    ("vita", "PS Vita"),
    ("carousel", "Carousel"),
    ("ipod", "iPod"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shape {
    #[default]
    Xmb,
    Ps5,
    Switch,
    Wii,
    Vita,
    Carousel,
    Ipod,
}

impl Shape {
    pub const ALL: [Shape; 7] = [Shape::Xmb, Shape::Ps5, Shape::Switch, Shape::Wii, Shape::Vita, Shape::Carousel, Shape::Ipod];

    pub fn parse(name: &str) -> Shape {
        LAYOUTS.iter().position(|l| l.0 == name).map_or(Shape::Xmb, |i| Shape::ALL[i])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Back to the game (or the desktop).
    Return,
    Shot,
    EndGame,
    App(usize),
    /// A game from another launcher or an emulator: its command.
    Start(String),
    /// One of LeafyUI's own windows.
    Own(&'static str),
    Slider(Kind),
    Toggle(Kind),
    Player(&'static str),
    Layout,
    PadMouse,
    PadPause,
    Power(PowerAction),
}

impl Act {
    /// Asks for a second press.
    pub fn dangerous(&self) -> bool {
        matches!(self, Act::EndGame | Act::Power(PowerAction::Reboot | PowerAction::Shutdown | PowerAction::Logout))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    App(usize),
    Glyph(char),
    /// Steam's pictures of a game: square, wide, and one for the whole screen.
    Cover(String, String, Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub act: Act,
    pub label: String,
    pub sub: String,
    pub icon: Icon,
    /// A switch that is on.
    pub on: bool,
    /// A slider and where it stands.
    pub value: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cat {
    pub label: &'static str,
    pub glyph: char,
    pub items: Vec<Item>,
}

/// What the shell knows, for `build`.
pub struct Facts<'a> {
    pub game: Option<&'a str>,
    pub apps: &'a AppIndex,
    pub library: &'a [crate::library::Game],
    /// Title, artist, playing.
    pub song: Option<(&'a str, &'a str, bool)>,
    pub volume: f32,
    pub brightness: f32,
    pub wifi: bool,
    pub bluetooth: bool,
    pub dnd: bool,
    pub night: bool,
    pub ultra: bool,
    pub pad_mouse: bool,
    pub pad_pause: bool,
    pub shape: Shape,
}

/// Programs that only install or start games: not games themselves.
const LAUNCHERS: &[&str] = &["steam", "lutris", "bottles", "heroic", "rare", "itch", "proton", "gamescope", "gamehub", "cartridges", "playonlinux", "winetricks", "mangohud", "goverlay", "prismlauncher-", "legendary"];

fn is_game(e: &crate::apps::AppEntry) -> bool {
    let id = e.id.trim_end_matches(".desktop").to_lowercase();
    // `net.lutris.Lutris` and `steam` alike, not `Steamworld Dig`.
    let last = id.rsplit('.').next().unwrap_or(&id);
    AppCategory::of(&e.categories) == AppCategory::Games && !e.categories.iter().any(|c| c.eq_ignore_ascii_case("Development")) && !LAUNCHERS.contains(&last)
}

pub fn build(f: &Facts) -> Vec<Cat> {
    let item = |act: Act, label: &str, sub: String, g: char| Item { act, label: label.into(), sub, icon: Icon::Glyph(g), on: false, value: None };
    let switch = |act: Act, label: &str, on: bool, g: char| Item { act, label: t(label).into(), sub: t(if on { "On" } else { "Off" }).into(), icon: Icon::Glyph(g), on, value: None };
    let slide = |kind: Kind, label: &str, v: f32, g: char| Item { act: Act::Slider(kind), label: t(label).into(), sub: format!("{:.0}%", v * 100.0), icon: Icon::Glyph(g), on: false, value: Some(v) };
    let mut cats = Vec::new();
    if let Some(title) = f.game {
        cats.push(Cat {
            label: t("Now"),
            glyph: glyph::PLAY,
            items: vec![
                item(Act::Return, t("Back to the game"), title.into(), glyph::PLAY),
                item(Act::Shot, t("Screenshot"), title.into(), glyph::CAMERA),
                item(Act::EndGame, t("End the game"), title.into(), glyph::X),
            ],
        });
    }
    // Games only: apps have Start. The ones played most come first.
    let order = f.apps.by_use();
    let art = |g: &crate::library::Game| {
        let name = |p: &std::path::PathBuf| format!("{}{}", crate::iconcache::COVER, p.display());
        let (square, wide) = (g.cover.as_ref().or(g.wide.as_ref())?, g.wide.as_ref().or(g.cover.as_ref())?);
        Some(Icon::Cover(name(square), name(wide), g.hero.as_ref().map(|p| format!("{}{}", crate::iconcache::HERO, p.display()))))
    };
    let app = |i: &usize| {
        let e = &f.apps.entries[*i];
        let icon = crate::library::steam_id(&e.exec).and_then(|id| f.library.iter().find(|g| g.steam == Some(id))).and_then(&art);
        Item { act: Act::App(*i), label: e.name.clone(), sub: String::new(), icon: icon.unwrap_or(Icon::App(*i)), on: false, value: None }
    };
    let mut names = std::collections::HashSet::new();
    let mut games: Vec<Item> = order.iter().filter(|i| is_game(&f.apps.entries[**i]) && names.insert(f.apps.entries[**i].name.to_lowercase())).map(app).collect();
    // Other launchers' games without an entry in the menu, the last played
    // first.
    let one = |g: &crate::library::Game| {
        let ready = !g.run.is_empty();
        let sub = if ready { g.from.clone() } else { format!("{} · {}", g.from, t("no emulator for it, get one in the Store")) };
        Item { act: if ready { Act::Start(g.run.clone()) } else { Act::Own("store") }, label: g.name.clone(), sub, icon: art(g).unwrap_or(Icon::Glyph(glyph::GAME_CONTROLLER)), on: false, value: None }
    };
    let entries: std::collections::HashSet<u32> = f.apps.entries.iter().filter_map(|e| crate::library::steam_id(&e.exec)).collect();
    let mut more: Vec<_> = f.library.iter().filter(|g| !g.rom && !g.steam.is_some_and(|id| entries.contains(&id)) && !names.contains(&g.name.to_lowercase())).collect();
    more.sort_by(|a, b| b.played.cmp(&a.played).then_with(|| a.name.cmp(&b.name)));
    games.extend(more.into_iter().map(one));
    let old: Vec<Item> = f.library.iter().filter(|g| g.rom).map(one).collect();
    if games.is_empty() {
        games.push(item(Act::Own("store"), t("Get a game"), t("Open the Store").into(), glyph::DESKTOP));
    }
    cats.push(Cat { label: t("Games"), glyph: glyph::GAME_CONTROLLER, items: games });
    if !old.is_empty() {
        cats.push(Cat { label: t("Emulators"), glyph: glyph::SQUARES, items: old });
    }
    let shape = LAYOUTS[Shape::ALL.iter().position(|s| *s == f.shape).unwrap_or(0)].1;
    let mut settings = Vec::new();
    if let Some((title, artist, playing)) = f.song {
        let what = if artist.is_empty() { title.into() } else { format!("{title} · {artist}") };
        settings.push(item(Act::Player("play-pause"), t(if playing { "Pause the music" } else { "Play the music" }), what, if playing { glyph::PAUSE } else { glyph::MUSIC_NOTES }));
    }
    settings.extend([
            slide(Kind::Vol, "Volume", f.volume, glyph::SPEAKER_HIGH),
            slide(Kind::Bright, "Brightness", f.brightness, glyph::SUN),
            item(Act::Layout, t("Layout"), t(shape).into(), glyph::PALETTE),
            switch(Act::Toggle(Kind::Wifi), "Wi-Fi", f.wifi, if f.wifi { glyph::WIFI_HIGH } else { glyph::WIFI_SLASH }),
            switch(Act::Toggle(Kind::Bt), "Bluetooth", f.bluetooth, glyph::BLUETOOTH),
            switch(Act::Toggle(Kind::Dnd), "Do not disturb", f.dnd, glyph::BELL_SLASH),
            switch(Act::Toggle(Kind::Night), "Night light", f.night, glyph::MOON),
            switch(Act::Toggle(Kind::Ultra), "Ultra Leafy", f.ultra, glyph::LEAF),
            switch(Act::PadMouse, "The gamepad moves the pointer", f.pad_mouse, glyph::GAME_CONTROLLER),
            switch(Act::PadPause, "Pause the game on this screen", f.pad_pause, glyph::PAUSE),
            item(Act::Own("settings"), t("All settings"), String::new(), glyph::GEAR),
    ]);
    cats.push(Cat { label: t("Settings"), glyph: glyph::GEAR, items: settings });
    cats.push(Cat {
        label: t("Power"),
        glyph: glyph::POWER,
        items: [PowerAction::Lock, PowerAction::Suspend, PowerAction::Logout, PowerAction::Reboot, PowerAction::Shutdown]
            .into_iter()
            .map(|a| item(Act::Power(a), t(a.label()), String::new(), a.glyph()))
            .collect(),
    });
    cats
}

/// What lies under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Item(usize),
    Cat(usize),
    Ok,
    Back,
    CatStep(i32),
    Page(i32),
    NextLayout,
    Slider,
}

/// What a press or a key asks the shell for.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    None,
    Run(Act),
    /// The slider picked now goes to this value.
    Set(Kind, f32),
    Close,
    NextLayout,
}

const ARMED: Duration = Duration::from_secs(4);
const HERO_REST: Duration = Duration::from_millis(220);
/// Rows of Wii channels on a page.
const WII_ROWS: usize = 3;
/// Vita bubbles: columns from the middle, by rows of 3, 4 and 3.
const BUBBLES: [(f32, usize); 10] = [(-1.0, 0), (0.0, 0), (1.0, 0), (-1.5, 1), (-0.5, 1), (0.5, 1), (1.5, 1), (-1.0, 2), (0.0, 2), (1.0, 2)];

/// The pictures behind it, made once for the theme's colours.
struct Backdrop {
    key: [u8; 8],
    veil: Arc<Image>,
    wave: Arc<Image>,
}

#[derive(Default)]
pub struct Console {
    pub open: bool,
    pub shape: Shape,
    pub cats: Vec<Cat>,
    pub cat: usize,
    /// The item picked in every category.
    pub sel: Vec<usize>,
    /// The row of categories has the focus.
    pub on_cats: bool,
    /// Left and right change the slider instead of moving on.
    pub adjusting: bool,
    pub armed: Option<(Act, Instant)>,
    /// The game that waits underneath, and whether it is stopped.
    pub game: Option<(leafy_core::state::WindowId, String)>,
    pub frozen: bool,
    /// Button names: `Some(true)` for ✕ and ○, `None` for a keyboard.
    pub sony: Option<bool>,
    pub refreshed: Option<Instant>,
    /// The time of the last tick.
    now: Option<Instant>,
    pub spring: SpringState,
    item_at: SpringState,
    cat_at: SpringState,
    /// The page (Wii, Vita) or the first row (iPod).
    page_at: SpringState,
    /// 0 → 1 after the category changed: the new items slide in.
    swap: SpringState,
    swap_from: f32,
    cols: usize,
    rows: usize,
    top: usize,
    started: Option<Instant>,
    hits: Vec<(Rect, Hit)>,
    pressed: Option<Hit>,
    track: Rect,
    backdrop: Option<Backdrop>,
    /// PS5: the picked game's picture behind everything, since when it is
    /// picked, and how far it has come up.
    hero: Option<(String, Instant)>,
    hero_at: SpringState,
    hero_here: bool,
}

fn spring(token: (f32, f32)) -> Spring {
    Spring::token(token)
}

fn middle(r: Rect, w: f32, h: f32) -> Rect {
    Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h)
}

fn grow(r: Rect, by: f32) -> Rect {
    Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// The size everything is measured in: a 1180×700 screen is 1.
pub fn unit(screen: Rect) -> f32 {
    (screen.w / 1180.0).min(screen.h / 700.0).clamp(0.5, 2.4)
}

/// Between the clock and the row of hints.
fn body(screen: Rect, u: f32) -> Rect {
    Rect::new(screen.x, screen.y + 84.0 * u, screen.w, (screen.h - 150.0 * u).max(1.0))
}

/// Where a frame puts everything: index, rectangle, how near to the pick
/// (1 = it). Far ones first.
#[derive(Default)]
pub struct Placed {
    pub items: Vec<(usize, Rect, f32)>,
    pub cats: Vec<(usize, Rect, f32)>,
}

impl Console {
    pub fn t(&self) -> f32 {
        self.spring.position.clamp(0.0, 1.0)
    }

    pub fn visible(&self) -> bool {
        self.open || self.t() > 0.004
    }

    pub fn show(&mut self, shape: Shape, cats: Vec<Cat>) {
        self.open = true;
        self.rows = self.rows.max(6);
        self.shape = shape;
        self.cats = cats;
        self.cat = 0;
        self.sel = vec![0; self.cats.len()];
        self.on_cats = shape == Shape::Ipod;
        self.adjusting = false;
        self.armed = None;
        self.started = Some(Instant::now());
        self.settle();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.adjusting = false;
        self.armed = None;
        self.pressed = None;
    }

    pub fn set_shape(&mut self, shape: Shape) {
        self.shape = shape;
        self.on_cats = false;
        self.adjusting = false;
        self.top = 0;
        self.settle();
    }

    /// Everything where it belongs, at once.
    fn settle(&mut self) {
        self.item_at.reset_to(self.pick() as f32);
        self.cat_at.reset_to(self.cat as f32);
        self.swap.reset_to(1.0);
        self.scroll_top();
        self.page_at.reset_to(self.page());
    }

    /// The same screen with newer facts (a volume, a song, a new app).
    /// True when something looks different.
    pub fn refresh(&mut self, cats: Vec<Cat>) -> bool {
        if cats == self.cats {
            return false;
        }
        let was = self.cats.get(self.cat).map(|c| c.glyph);
        let act = self.item().map(|i| i.act.clone());
        let mut sel: Vec<usize> = cats.iter().map(|c| self.cats.iter().position(|o| o.glyph == c.glyph).map_or(0, |i| self.sel[i])).collect();
        self.cat = cats.iter().position(|c| Some(c.glyph) == was).unwrap_or(self.cat.min(cats.len().saturating_sub(1)));
        self.cats = cats;
        for (s, c) in sel.iter_mut().zip(&self.cats) {
            *s = (*s).min(c.items.len().saturating_sub(1));
        }
        self.sel = sel;
        // The same item stays picked when others came before it.
        if let Some(i) = act.and_then(|a| self.items().iter().position(|i| i.act == a)) {
            self.sel[self.cat] = i;
        }
        true
    }

    pub fn items(&self) -> &[Item] {
        self.cats.get(self.cat).map_or(&[], |c| &c.items)
    }

    pub fn pick(&self) -> usize {
        self.sel.get(self.cat).copied().unwrap_or(0)
    }

    pub fn item(&self) -> Option<&Item> {
        self.items().get(self.pick())
    }

    fn per_page(&self) -> usize {
        match self.shape {
            Shape::Wii => self.cols.max(1) * WII_ROWS,
            Shape::Vita => BUBBLES.len(),
            _ => usize::MAX,
        }
    }

    fn page(&self) -> f32 {
        match self.shape {
            Shape::Ipod => self.top as f32,
            _ => (self.pick() / self.per_page()) as f32,
        }
    }

    fn scroll_top(&mut self) {
        let at = if self.on_cats { self.cat } else { self.pick() };
        let n = if self.on_cats { self.cats.len() } else { self.items().len() };
        let rows = self.rows.max(1);
        self.top = self.top.clamp((at + 1).saturating_sub(rows), at).min(n.saturating_sub(rows.min(n)));
    }

    fn select(&mut self, i: usize) -> bool {
        let n = self.items().len();
        let i = i.min(n.saturating_sub(1));
        self.armed = None;
        self.adjusting = false;
        let moved = self.pick() != i;
        if let Some(s) = self.sel.get_mut(self.cat) {
            *s = i;
        }
        moved
    }

    pub fn step_cat(&mut self, by: i32) -> bool {
        let to = (self.cat as i32 + by).clamp(0, self.cats.len() as i32 - 1) as usize;
        self.to_cat(to)
    }

    fn to_cat(&mut self, to: usize) -> bool {
        if to == self.cat || to >= self.cats.len() {
            return false;
        }
        self.swap_from = if to > self.cat { 1.0 } else { -1.0 };
        self.cat = to;
        self.armed = None;
        self.adjusting = false;
        self.top = 0;
        self.item_at.reset_to(self.pick() as f32);
        self.swap.reset_to(0.0);
        self.scroll_top();
        self.page_at.reset_to(self.page());
        true
    }

    /// The D-pad, the arrows, a stick.
    pub fn nav(&mut self, dir: Dir) -> Event {
        let side = match dir {
            Dir::Left => -1i32,
            Dir::Right => 1,
            _ => 0,
        };
        let down = match dir {
            Dir::Up => -1i32,
            Dir::Down => 1,
            _ => 0,
        };
        let slider = self.item().and_then(|i| match (&i.act, i.value) {
            (Act::Slider(k), Some(v)) => Some((*k, v)),
            _ => None,
        });
        // In a list left and right have nothing else to do on a slider.
        let listed = matches!(self.shape, Shape::Xmb | Shape::Ipod) && !self.on_cats;
        if let Some((kind, v)) = slider.filter(|_| self.adjusting || (listed && side != 0)) {
            return self.set(kind, v + 0.05 * if side != 0 { side } else { -down } as f32);
        }
        let i = self.pick() as i32;
        let n = self.items().len() as i32;
        let go = |c: &mut Self, to: i32| {
            if (0..n).contains(&to) {
                c.select(to as usize);
            }
        };
        match self.shape {
            Shape::Xmb => {
                if side != 0 {
                    self.step_cat(side);
                } else {
                    go(self, i + down);
                }
            }
            Shape::Ipod => {
                if self.on_cats && down != 0 {
                    self.step_cat(down);
                } else if down != 0 {
                    go(self, i + down);
                } else {
                    self.on_cats = side < 0;
                }
                self.scroll_top();
            }
            Shape::Ps5 | Shape::Carousel | Shape::Switch => {
                // Categories above the tiles, on the Switch under them.
                let to_cats = if self.shape == Shape::Switch { 1 } else { -1 };
                if down != 0 {
                    self.on_cats = down == to_cats;
                    self.armed = None;
                } else if self.on_cats {
                    self.step_cat(side);
                } else {
                    go(self, i + side);
                }
            }
            Shape::Wii => {
                let cols = self.cols.max(1) as i32;
                let page = cols * WII_ROWS as i32;
                if self.on_cats {
                    if side != 0 {
                        self.step_cat(side);
                    } else if down < 0 {
                        self.on_cats = false;
                    }
                } else if side != 0 {
                    let col = i % cols;
                    if (0..cols).contains(&(col + side)) {
                        go(self, i + side);
                    } else {
                        // Over the edge: the next page, in the same row.
                        let to = i + side * (page - cols + 1);
                        if to >= 0 && (to / page) * page < n {
                            go(self, to.min(n - 1));
                        }
                    }
                } else {
                    let row = (i % page) / cols;
                    let to = i + down * cols;
                    if down > 0 && (row + 1 == WII_ROWS as i32 || to >= n) {
                        self.on_cats = true;
                        self.armed = None;
                    } else if (0..WII_ROWS as i32).contains(&(row + down)) {
                        go(self, to);
                    }
                }
            }
            Shape::Vita => {
                if self.on_cats {
                    if side != 0 {
                        self.step_cat(side);
                    } else if down > 0 {
                        self.on_cats = false;
                    }
                } else if side != 0 {
                    go(self, i + side);
                } else {
                    match self.bubble(i as usize, down) {
                        Some(to) => go(self, to as i32),
                        None if down < 0 => self.on_cats = true,
                        None => {}
                    }
                }
            }
        }
        Event::None
    }

    /// The nearest bubble in the row above or below, on the next page past
    /// the edge.
    fn bubble(&self, i: usize, down: i32) -> Option<usize> {
        let (page, slot) = (i / BUBBLES.len(), i % BUBBLES.len());
        let (x, row) = BUBBLES[slot];
        let line = page as i32 * 3 + row as i32 + down;
        if line < 0 {
            return None;
        }
        let (page, row) = (line as usize / 3, line as usize % 3);
        (0..BUBBLES.len())
            .filter(|s| BUBBLES[*s].1 == row && page * BUBBLES.len() + s < self.items().len())
            .min_by(|a, b| (BUBBLES[*a].0 - x).abs().total_cmp(&(BUBBLES[*b].0 - x).abs()))
            .map(|s| page * BUBBLES.len() + s)
    }

    fn set(&mut self, kind: Kind, v: f32) -> Event {
        let v = (v * 100.0).round().clamp(0.0, 100.0) / 100.0;
        let (cat, i) = (self.cat, self.pick());
        if let Some(item) = self.cats.get_mut(cat).and_then(|c| c.items.get_mut(i)) {
            item.value = Some(v);
            item.sub = format!("{:.0}%", v * 100.0);
        }
        Event::Set(kind, v)
    }

    pub fn ok(&mut self, now: Instant) -> Event {
        if self.on_cats {
            self.on_cats = false;
            self.scroll_top();
            return Event::None;
        }
        let Some(item) = self.item() else { return Event::None };
        if item.value.is_some() {
            self.adjusting = !self.adjusting;
            return Event::None;
        }
        let act = item.act.clone();
        if act.dangerous() && !self.armed.as_ref().is_some_and(|(a, at)| *a == act && now.duration_since(*at) < ARMED) {
            self.armed = Some((act, now));
            return Event::None;
        }
        self.armed = None;
        Event::Run(act)
    }

    pub fn back(&mut self) -> Event {
        if self.adjusting {
            self.adjusting = false;
        } else if self.armed.is_some() {
            self.armed = None;
        } else if self.shape == Shape::Ipod && !self.on_cats {
            self.on_cats = true;
            self.scroll_top();
        } else {
            return Event::Close;
        }
        Event::None
    }

    // ---- pointer and finger ------------------------------------------------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|h| h.1)
    }

    fn slide_to(&mut self, x: f32) -> Event {
        let Some(Act::Slider(kind)) = self.item().map(|i| i.act.clone()) else { return Event::None };
        let v = (x - self.track.x) / self.track.w.max(1.0);
        self.set(kind, v)
    }

    pub fn press(&mut self, x: f32, y: f32, now: Instant) -> Event {
        let hit = self.hit(x, y);
        self.pressed = hit;
        match hit {
            Some(Hit::Item(i)) => {
                let moved = self.select(i) || std::mem::take(&mut self.on_cats);
                self.scroll_top();
                // In a carousel the ones aside come to the middle first; a
                // slider is dragged, not opened.
                let slider = self.item().is_some_and(|i| i.value.is_some());
                if slider || (moved && self.shape == Shape::Carousel) {
                    Event::None
                } else {
                    self.ok(now)
                }
            }
            Some(Hit::Cat(i)) => {
                self.to_cat(i);
                self.on_cats = false;
                self.scroll_top();
                Event::None
            }
            Some(Hit::Ok) => self.ok(now),
            Some(Hit::Back) => self.back(),
            Some(Hit::CatStep(by)) => {
                self.step_cat(by);
                Event::None
            }
            Some(Hit::Page(by)) => {
                self.scroll(by);
                Event::None
            }
            Some(Hit::NextLayout) => Event::NextLayout,
            Some(Hit::Slider) => self.slide_to(x),
            None => Event::None,
        }
    }

    pub fn motion(&mut self, x: f32, _y: f32) -> Event {
        if self.pressed == Some(Hit::Slider) {
            return self.slide_to(x);
        }
        Event::None
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed.is_some()
    }

    pub fn release(&mut self) {
        self.pressed = None;
    }

    /// The mouse wheel: the next item, or the next page.
    pub fn scroll(&mut self, by: i32) {
        let by = by.signum();
        match self.shape {
            Shape::Wii | Shape::Vita => {
                let page = self.per_page() as i32;
                let to = self.pick() as i32 + by * page;
                let n = self.items().len() as i32;
                if to >= 0 && to / page * page < n {
                    self.select(to.min(n - 1) as usize);
                }
            }
            Shape::Ipod => {
                self.nav(if by > 0 { Dir::Down } else { Dir::Up });
            }
            _ => {
                let to = self.pick() as i32 + by;
                if to >= 0 {
                    self.select(to as usize);
                }
            }
        }
    }

    // ---- motion ------------------------------------------------------------

    pub fn is_moving(&self) -> bool {
        self.spring.is_moving() || (self.visible() && ([&self.item_at, &self.cat_at, &self.page_at, &self.swap, &self.hero_at].iter().any(|s| s.is_moving()) || self.hero.as_ref().is_some_and(|h| !self.hero_here && self.now.is_some_and(|n| n.saturating_duration_since(h.1) < HERO_REST * 2))))
    }

    /// The waves of the XMB drift on their own.
    pub fn is_ambient(&self) -> bool {
        self.open && self.shape == Shape::Xmb
    }

    pub fn tick(&mut self, now: Instant, dt: f32, animate: bool) -> bool {
        self.now = Some(now);
        if self.armed.as_ref().is_some_and(|(_, at)| now.duration_since(*at) >= ARMED) {
            self.armed = None;
        }
        let want = if self.open { 1.0 } else { 0.0 };
        if !self.visible() && want == 0.0 {
            if !self.cats.is_empty() {
                // Nothing of it stays in memory while it is closed.
                *self = Console { spring: self.spring, sony: self.sony, cols: self.cols, rows: self.rows, ..Default::default() };
            }
            return false;
        }
        if self.shape == Shape::Ipod {
            self.scroll_top();
        }
        let name = match self.item().map(|i| &i.icon) {
            Some(Icon::Cover(_, _, Some(h))) if self.shape == Shape::Ps5 => Some(h.clone()),
            _ => None,
        };
        if self.hero.as_ref().map(|h| &h.0) != name.as_ref() {
            self.hero = name.map(|n| (n, now));
            self.hero_here = false;
            self.hero_at.reset_to(0.0);
        }
        let hero = if self.hero_here { 1.0 } else { 0.0 };
        let goals = [(5, hero), (0, want), (1, self.pick() as f32), (2, self.cat as f32), (3, self.page()), (4, 1.0)];
        for (which, goal) in goals {
            let (s, tok) = match which {
                0 => (&mut self.spring, tokens::EFFECTS_DEFAULT),
                1 => (&mut self.item_at, tokens::SPATIAL_DEFAULT),
                2 => (&mut self.cat_at, tokens::SPATIAL_DEFAULT),
                3 => (&mut self.page_at, tokens::SPATIAL_DEFAULT),
                5 => (&mut self.hero_at, tokens::SPATIAL_SLOW),
                _ => (&mut self.swap, tokens::SPATIAL_DEFAULT),
            };
            if animate {
                s.set_target(goal);
                s.update(spring(tok), dt);
            } else {
                s.reset_to(goal);
            }
        }
        self.is_moving()
    }

    // ---- geometry ----------------------------------------------------------

    /// Tabs of text: rounded pills in a row from `x`, or around the middle.
    fn tabs(&self, text: &TextEngine, b: Rect, u: f32, center: bool) -> Vec<(usize, Rect, f32)> {
        let widths: Vec<f32> = self.cats.iter().map(|c| text.measure(c.label, MEDIUM, 17.0 * u) + 40.0 * u).collect();
        let gap = 6.0 * u;
        let total: f32 = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
        // Too many for the screen: they move so the picked one shows.
        let at: f32 = widths.iter().take(self.cat).map(|w| w + gap).sum::<f32>() + widths.get(self.cat).map_or(0.0, |w| w * 0.5);
        let room = b.w - 80.0 * u;
        let mut x = if total > room {
            b.x + 40.0 * u - (at - room * 0.5).clamp(0.0, total - room)
        } else if center {
            b.x + (b.w - total) * 0.5
        } else {
            b.x + 40.0 * u
        };
        widths
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let r = Rect::new(x, b.y, *w, 40.0 * u);
                x += w + gap;
                (i, r, (1.0 - (i as f32 - self.cat_at.position).abs()).clamp(0.0, 1.0))
            })
            .collect()
    }

    fn rounds(&self, b: Rect, u: f32, y: f32) -> Vec<(usize, Rect, f32)> {
        let (d, gap) = (60.0 * u, 26.0 * u);
        let n = self.cats.len() as f32;
        let x = b.x + (b.w - n * d - (n - 1.0).max(0.0) * gap) * 0.5;
        (0..self.cats.len()).map(|i| (i, Rect::new(x + i as f32 * (d + gap), y, d, d), (1.0 - (i as f32 - self.cat_at.position).abs()).clamp(0.0, 1.0))).collect()
    }

    /// The iPod's menu: the list, and the picture beside it when there is
    /// room for one.
    fn halves(b: Rect, u: f32) -> (Rect, Option<Rect>) {
        let m = 40.0 * u;
        let whole = Rect::new(b.x + m, b.y + 44.0 * u, b.w - 2.0 * m, b.h - 44.0 * u);
        if b.w < 860.0 * u {
            return (whole, None);
        }
        let w = whole.w * 0.46;
        (Rect::new(whole.x, whole.y, w, whole.h), Some(Rect::new(whole.x + w + m, b.y, whole.w - w - m, b.h)))
    }

    pub fn place(&mut self, text: &TextEngine, screen: Rect) -> Placed {
        let u = unit(screen);
        let b = body(screen, u);
        let n = self.items().len();
        let near = |i: usize, at: f32| (1.0 - (i as f32 - at).abs()).clamp(0.0, 1.0);
        let at = self.item_at.position;
        let mut out = Placed::default();
        match self.shape {
            Shape::Xmb => {
                let (cx, cy) = (b.x + (b.w * 0.2).max(90.0 * u), b.y + b.h * 0.27);
                for i in 0..self.cats.len() {
                    let d = i as f32 - self.cat_at.position;
                    let k = (1.0 - d.abs()).clamp(0.0, 1.0);
                    let s = (56.0 + 34.0 * k) * u;
                    out.cats.push((i, Rect::new(cx + d * 140.0 * u - s * 0.5, cy - s * 0.5, s, s), k));
                }
                let (h, pitch) = (66.0 * u, 72.0 * u);
                for i in 0..n {
                    let d = i as f32 - at;
                    // Past ones go over the row of categories.
                    let (below, above) = (cy + 122.0 * u, cy - 96.0 * u);
                    let y = if d >= 0.0 {
                        below + d * pitch
                    } else if d > -1.0 {
                        mix(below, above, -d)
                    } else {
                        above + (d + 1.0) * pitch
                    };
                    let x = cx - 40.0 * u;
                    out.items.push((i, Rect::new(x, y - h * 0.5, (640.0 * u).min(b.right() - 20.0 * u - x), h), near(i, at)));
                }
            }
            Shape::Ps5 => {
                out.cats = self.tabs(text, b, u, false);
                let (small, big, gap) = (92.0 * u, 148.0 * u, 16.0 * u);
                for i in 0..n {
                    let d = i as f32 - at;
                    let s = small + (big - small) * near(i, at);
                    let x = b.x + 40.0 * u + d * (small + gap) + d.clamp(0.0, 1.0) * (big - small);
                    out.items.push((i, Rect::new(x, b.y + 62.0 * u, s, s), near(i, at)));
                }
            }
            Shape::Switch => {
                let s = (216.0 * u).min(b.h * 0.44);
                let (gap, m) = (14.0 * u, 60.0 * u);
                let total = n as f32 * (s + gap) - gap + 2.0 * m;
                let scroll = (at * (s + gap) + m + s * 0.5 - b.w * 0.5).clamp(0.0, (total - b.w).max(0.0));
                let y = b.y + (b.h - 128.0 * u - s) * 0.62;
                for i in 0..n {
                    out.items.push((i, Rect::new(b.x + m + i as f32 * (s + gap) - scroll, y, s, s), near(i, at)));
                }
                out.cats = self.rounds(b, u, b.bottom() - 100.0 * u);
            }
            Shape::Wii => {
                out.cats = self.rounds(b, u, b.bottom() - 82.0 * u);
                let m = 64.0 * u;
                let g = Rect::new(b.x + m, b.y, b.w - 2.0 * m, b.h - 118.0 * u);
                self.cols = if g.w > g.h * 1.25 { 4 } else { 3 };
                let gap = 16.0 * u;
                let w = (g.w - gap * (self.cols - 1) as f32) / self.cols as f32;
                let h = (g.h - gap * (WII_ROWS - 1) as f32) / WII_ROWS as f32;
                for i in 0..n {
                    let slot = i % self.per_page();
                    let page = (i / self.per_page()) as f32 - self.page_at.position;
                    let (c, r) = (slot % self.cols, slot / self.cols);
                    out.items.push((i, Rect::new(g.x + c as f32 * (w + gap) + page * b.w, g.y + r as f32 * (h + gap), w, h), near(i, at)));
                }
            }
            Shape::Vita => {
                out.cats = self.tabs(text, b, u, true);
                let g = Rect::new(b.x, b.y + 52.0 * u, b.w, b.h - 52.0 * u);
                let (px, py) = ((178.0 * u).min(g.w * 0.235), g.h / 3.0);
                let s = (py - 40.0 * u).min(px * 0.72);
                for i in 0..n {
                    let (x, row) = BUBBLES[i % BUBBLES.len()];
                    let page = (i / BUBBLES.len()) as f32 - self.page_at.position;
                    let d = s * (1.0 + 0.14 * near(i, at));
                    let cx = g.x + g.w * 0.5 + x * px;
                    let cy = g.y + (row as f32 + 0.5) * py - 12.0 * u + page * g.h;
                    out.items.push((i, Rect::new(cx - d * 0.5, cy - d * 0.5, d, d), near(i, at)));
                }
            }
            Shape::Carousel => {
                out.cats = self.tabs(text, b, u, true);
                let big = (310.0 * u).min(b.h * 0.58).min(b.w * 0.4);
                let (small, gap) = (big * 0.52, 18.0 * u);
                let cy = b.y + 66.0 * u + big * 0.5;
                for i in 0..n {
                    let d = i as f32 - at;
                    let s = small + (big - small) * near(i, at);
                    // Neighbours stand right beside the big one, then evenly.
                    let first = big * 0.5 + gap + small * 0.5;
                    let off = if d.abs() <= 1.0 { d * first } else { d.signum() * (first + (d.abs() - 1.0) * (small + gap)) };
                    out.items.push((i, Rect::new(b.x + b.w * 0.5 + off - s * 0.5, cy - s * 0.5, s, s), near(i, at)));
                }
            }
            Shape::Ipod => {
                let (list, _) = Self::halves(b, u);
                let h = 54.0 * u;
                self.rows = ((list.h / h) as usize).max(1);
                let count = if self.on_cats { self.cats.len() } else { n };
                let rows = (0..count).map(|i| {
                    let picked = i == if self.on_cats { self.cat } else { self.pick() };
                    (i, Rect::new(list.x, list.y + (i as f32 - self.page_at.position) * h, list.w, h - 4.0 * u), if picked { 1.0 } else { 0.0 })
                });
                if self.on_cats {
                    out.cats = rows.collect();
                } else {
                    out.items = rows.collect();
                }
            }
        }
        // Only what shows, the nearest on top.
        let seen = grow(b, 40.0 * u);
        out.items.retain(|(_, r, _)| r.right() > seen.x && r.x < seen.right() && r.bottom() > seen.y && r.y < seen.bottom());
        out.items.sort_by(|a, b| (b.0 as f32 - at).abs().total_cmp(&(a.0 as f32 - at).abs()));
        out
    }
}

/// What is drawn around the items.
pub struct Look<'a> {
    pub theme: &'a Theme,
    pub weight: IconWeight,
    pub clock: &'a str,
    pub date: &'a str,
    pub battery: Option<f32>,
    pub charging: bool,
    pub battery_style: leafy_core::config::BatteryStyle,
    pub online: bool,
    pub signal: Option<u8>,
    pub user: &'a str,
    pub still: bool,
}

fn say(scene: &mut Scene, text: &mut TextEngine, quads: &mut Vec<TextQuad>, s: &str, font: u8, px: f32, x: f32, y: f32, color: Color, clip: Rect) {
    quads.clear();
    text.layout(s, font, px, x, y, color, quads);
    scene.push_text(quads, Some(clip));
}

/// A line around the middle of `r`, cut to its width.
fn centered(scene: &mut Scene, text: &mut TextEngine, quads: &mut Vec<TextQuad>, s: &str, font: u8, px: f32, r: Rect, y: f32, color: Color) {
    let s = text.fit(s, font, px, r.w);
    let w = text.measure(&s, font, px);
    say(scene, text, quads, &s, font, px, r.x + (r.w - w) * 0.5, y, color, Rect::new(r.x - 4.0, y - px * 1.4, r.w + 8.0, px * 2.0));
}

/// The colours falling from the top, and one silky wave: a soft body under a
/// bright line. Both repeat, so a wave drifts by moving its picture.
fn pictures(accent: Color, ground: Color, dark: bool) -> (Image, Image) {
    let (w, h) = (4u32, 96u32);
    let mut veil = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let k = y as f32 / (h - 1) as f32;
        let (c, a) = if k < 0.55 { (accent, 0.30 * (1.0 - k / 0.55)) } else { (ground, (k - 0.55) / 0.45 * if dark { 0.45 } else { 0.25 }) };
        for _ in 0..w {
            veil.extend_from_slice(&[c.r, c.g, c.b, (a * 255.0) as u8]);
        }
    }
    let (ww, wh) = (512u32, 128u32);
    let line = accent.mix(if dark { Color::WHITE } else { Color::BLACK }, 0.35);
    let mut wave = vec![0u8; (ww * wh * 4) as usize];
    for x in 0..ww {
        let p = x as f32 / ww as f32 * std::f32::consts::TAU;
        let top = 44.0 + 18.0 * p.sin() + 9.0 * (2.0 * p + 1.3).sin() + 4.0 * (3.0 * p + 0.4).sin();
        for y in 0..wh {
            let d = y as f32 - top;
            let glow = (1.0 - (d.abs() / 2.2)).clamp(0.0, 1.0) * 0.55;
            let fill = if d > 0.0 { 0.20 * (1.0 - d / (wh as f32 - top)).clamp(0.0, 1.0).powf(1.4) } else { 0.0 };
            let i = ((y * ww + x) * 4) as usize;
            wave[i..i + 4].copy_from_slice(&[line.r, line.g, line.b, ((glow + fill).min(1.0) * 255.0) as u8]);
        }
    }
    (Image { width: w, height: h, rgba: veil }, Image { width: ww, height: wh, rgba: wave })
}

struct Painter<'a> {
    look: &'a Look<'a>,
    apps: &'a AppIndex,
    icons: &'a mut IconCache,
    text: &'a mut TextEngine,
    quads: &'a mut Vec<TextQuad>,
    scene: &'a mut Scene,
    u: f32,
}

impl Painter<'_> {
    fn icon(&mut self, r: Rect, icon: &Icon, big: bool, color: Color) {
        match icon {
            Icon::Glyph(g) => iconfont::draw(self.scene, self.text, r, *g, self.look.weight, color),
            Icon::Cover(square, wide, _) => match self.icons.get_big(if r.w > r.h * 1.25 { wide } else { square }) {
                Some(img) => {
                    self.scene.push_image(r, r.w.min(r.h) * 0.16, img);
                }
                None => iconfont::draw(self.scene, self.text, middle(r, r.h * 0.5, r.h * 0.5), glyph::GAME_CONTROLLER, self.look.weight, color),
            },
            Icon::App(i) => {
                let Some(app) = self.apps.entries.get(*i) else { return };
                if big {
                    if let Some(img) = self.icons.get_big(&app.icon) {
                        self.scene.push_image(r, r.w * 0.2, img);
                        return;
                    }
                }
                crate::shell::paint_app_icon_bare(r, app, self.icons, self.look.theme, self.text, self.scene);
            }
        }
    }

    /// One item as a tile: its icon on a pane, a level behind it when it is
    /// a slider, and a ring when it is the picked one.
    fn tile(&mut self, r: Rect, radius: f32, item: &Item, near: f32, ring: bool, armed: bool) {
        let theme = self.look.theme;
        let c = &theme.roles;
        if ring {
            let o = 5.0 * self.u;
            self.scene.push_ring_corners(grow(r, o), Corners::uniform(radius + o), grow(r, o * 0.4), Corners::uniform(radius + o * 0.4), if armed { c.error } else { c.primary });
        }
        let fill = if armed {
            c.error_container
        } else if item.on {
            c.primary_container
        } else {
            c.container_high.mix(c.container_highest, near).with_alpha(0.82)
        };
        crate::pane(self.scene, theme, r, Corners::uniform(radius), fill);
        if let Some(v) = item.value {
            let start = self.scene.cmds.len();
            let h = r.h * v.clamp(0.0, 1.0);
            self.scene.push_solid(r, radius, c.primary.with_alpha(0.28));
            self.scene.clip_from(start, Rect::new(r.x, r.bottom() - h, r.w, h));
        }
        if let Icon::Cover(square, wide, _) = &item.icon {
            // A cover is the tile.
            if let Some(img) = self.icons.get_big(if r.w > r.h * 1.25 { wide } else { square }) {
                self.scene.push_image(r, radius, img);
                crate::rim(self.scene, theme, r, Corners::uniform(radius), 1.0);
                return;
            }
        }
        let glyph = matches!(item.icon, Icon::Glyph(_));
        let s = r.w.min(r.h) * if glyph { 0.4 } else { 0.62 };
        let color = if armed {
            c.on_error_container
        } else if item.on {
            c.on_primary_container
        } else {
            c.on_surface
        };
        self.icon(middle(r, s, s), &item.icon, true, color);
    }

    /// A pill with a word, the picked one filled.
    fn tab(&mut self, r: Rect, label: &str, near: f32, focus: bool) {
        let theme = self.look.theme;
        let c = &theme.roles;
        let u = self.u;
        let radius = r.h * (0.5 - 0.2 * near);
        if focus {
            self.scene.push_ring_corners(grow(r, 4.0 * u), Corners::uniform(radius + 4.0 * u), grow(r, 1.5 * u), Corners::uniform(radius + 1.5 * u), c.primary);
        }
        crate::pane(self.scene, theme, r, Corners::uniform(radius), theme.control().mix(c.primary, near));
        centered(self.scene, self.text, self.quads, label, MEDIUM, 17.0 * u, r, r.y + r.h * 0.5 + 6.0 * u, c.on_surface.mix(c.on_primary, near));
    }

    fn round(&mut self, r: Rect, cat: &Cat, near: f32, focus: bool) {
        let theme = self.look.theme;
        let c = &theme.roles;
        let u = self.u;
        let radius = r.h * (0.5 - 0.2 * near);
        if focus {
            self.scene.push_ring_corners(grow(r, 5.0 * u), Corners::uniform(radius + 5.0 * u), grow(r, 2.0 * u), Corners::uniform(radius + 2.0 * u), c.primary);
        }
        crate::pane(self.scene, theme, r, Corners::uniform(radius), theme.control().mix(c.primary, near));
        iconfont::draw(self.scene, self.text, middle(r, r.w * 0.44, r.w * 0.44), cat.glyph, self.look.weight, c.on_surface.mix(c.on_primary, near));
    }

    fn line(&mut self, s: &str, font: u8, px: f32, r: Rect, y: f32, center: bool, color: Color) {
        if center {
            centered(self.scene, self.text, self.quads, s, font, px, r, y, color);
        } else {
            let s = self.text.fit(s, font, px, r.w);
            say(self.scene, self.text, self.quads, &s, font, px, r.x, y, color, Rect::new(r.x - 4.0, y - px * 1.4, r.w + 8.0, px * 2.0));
        }
    }
}

impl Console {
    fn sub_of(&self, item: &Item) -> (String, bool) {
        if self.armed.as_ref().is_some_and(|(a, _)| *a == item.act) {
            (t("Press again to confirm").into(), true)
        } else {
            (item.sub.clone(), false)
        }
    }

    /// The picked item's name, what it is, and its slider. Returns the end.
    fn title(&mut self, p: &mut Painter, r: Rect, center: bool, px: f32) -> f32 {
        let Some(item) = self.item().cloned() else { return r.y };
        let c = &p.look.theme.roles;
        let u = p.u;
        let (sub, armed) = self.sub_of(&item);
        p.line(&item.label, BOLD, px, r, r.y + px, center, c.on_surface);
        let mut y = r.y + px + 26.0 * u;
        if !sub.is_empty() {
            p.line(&sub, REGULAR, 16.0 * u, r, y, center, if armed { c.error } else { c.on_surface_variant });
        }
        y += 16.0 * u;
        if let Some(v) = item.value {
            let w = (420.0 * u).min(r.w);
            let track = Rect::new(if center { r.x + (r.w - w) * 0.5 } else { r.x }, y + 4.0 * u, w, 26.0 * u);
            self.slider(p, track, v);
            y = track.bottom() + 8.0 * u;
        }
        y
    }

    fn slider(&mut self, p: &mut Painter, track: Rect, v: f32) {
        crate::widgets::slider(p.scene, track, v, p.look.theme, p.u);
        self.track = track;
        self.hits.push((grow(track, 8.0 * p.u), Hit::Slider));
    }

    /// The clock and the battery, who or what is here.
    fn header(&mut self, p: &mut Painter, screen: Rect) {
        let u = p.u;
        let theme = p.look.theme;
        let c = &theme.roles;
        let row = Rect::new(screen.x + 40.0 * u, screen.y + 22.0 * u, screen.w - 80.0 * u, 44.0 * u);
        // Right: the time, with the day under it.
        let px = 26.0 * u;
        let w = p.text.measure(p.look.clock, BOLD, px).max(p.text.measure(p.look.date, REGULAR, 13.0 * u));
        let x = row.right() - w;
        let cw = p.text.measure(p.look.clock, BOLD, px);
        say(p.scene, p.text, p.quads, p.look.clock, BOLD, px, row.right() - cw, row.y + 22.0 * u, c.on_surface, row);
        let dw = p.text.measure(p.look.date, REGULAR, 13.0 * u);
        say(p.scene, p.text, p.quads, p.look.date, REGULAR, 13.0 * u, row.right() - dw, row.y + 40.0 * u, c.on_surface_variant, row);
        let mut right = x - 18.0 * u;
        // The bar's own icons, a little larger.
        let k = 1.2 * u;
        if let Some(b) = p.look.battery {
            let st = p.look.battery_style;
            if st.icon() {
                let w = crate::widgets::battery_icon_w(k, p.look.charging);
                right -= w;
                let inside = st == leafy_core::config::BatteryStyle::Inside;
                crate::widgets::battery_icon(p.scene, p.text, Rect::new(right, row.y, w, row.h), k, (b, p.look.charging, inside), c.on_surface, c.surface);
                right -= 5.0 * u;
            }
            if st.text() {
                let s = format!("{:.0}%", (b * 100.0).round());
                right -= p.text.measure(&s, MEDIUM, 15.0 * u);
                say(p.scene, p.text, p.quads, &s, MEDIUM, 15.0 * u, right, row.y + 27.5 * u, c.on_surface, row);
            }
            right -= 7.0 * u;
        }
        right -= 24.0 * u;
        crate::widgets::network_icon(p.scene, p.text, Rect::new(right, row.y, 24.0 * u, row.h), k, (p.look.online, p.look.signal), p.look.weight, c.on_surface);
        // Left: the game that waits, or the user.
        let (label, sub, mark) = match &self.game {
            Some((_, title)) => (title.as_str(), t(if self.frozen { "Paused" } else { "In the background" }), if self.frozen { glyph::PAUSE } else { glyph::PLAY }),
            None => (p.look.user, "", '\0'),
        };
        let disc = Rect::new(row.x, row.y, row.h, row.h);
        crate::pane(p.scene, theme, disc, Corners::uniform(disc.h * 0.5), c.primary_container);
        if mark == '\0' {
            let first: String = label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            centered(p.scene, p.text, p.quads, &first, BOLD, 20.0 * u, disc, disc.y + 29.0 * u, c.on_primary_container);
        } else {
            iconfont::draw(p.scene, p.text, middle(disc, 20.0 * u, 20.0 * u), mark, IconWeight::Fill, c.on_primary_container);
        }
        let room = Rect::new(disc.right() + 14.0 * u, row.y, (right - disc.right() - 40.0 * u).max(1.0), row.h);
        if sub.is_empty() {
            p.line(label, MEDIUM, 18.0 * u, room, row.y + 28.0 * u, false, c.on_surface);
        } else {
            p.line(label, MEDIUM, 17.0 * u, room, row.y + 19.0 * u, false, c.on_surface);
            p.line(sub, REGULAR, 13.0 * u, room, row.y + 37.0 * u, false, c.on_surface_variant);
        }
    }

    /// What the buttons do, and buttons for the mouse at the same time.
    fn footer(&mut self, p: &mut Painter, screen: Rect) {
        let u = p.u;
        let theme = p.look.theme;
        let c = &theme.roles;
        let [ok, back, left, right, other] = match self.sony {
            Some(true) => ["×", "○", "L1", "R1", "△"],
            Some(false) => ["A", "B", "LB", "RB", "Y"],
            None => ["Enter", "Esc", "PgUp", "PgDn", "Tab"],
        };
        let slider = self.item().is_some_and(|i| i.value.is_some()) && !self.on_cats;
        let verb = match () {
            _ if self.adjusting => "Done",
            _ if slider => "Adjust",
            _ if self.item().is_some_and(|i| matches!(i.act, Act::Toggle(_) | Act::PadMouse | Act::PadPause)) && !self.on_cats => "Switch",
            _ if self.item().is_some_and(|i| matches!(i.act, Act::App(_) | Act::Start(_))) && !self.on_cats => "Play it",
            _ => "Open",
        };
        let leave = if self.shape == Shape::Ipod && !self.on_cats || self.adjusting { "Back" } else { "Close" };
        let list = [
            (vec![(ok, Hit::Ok)], verb),
            (vec![(back, Hit::Back)], leave),
            (vec![(left, Hit::CatStep(-1)), (right, Hit::CatStep(1))], "Categories"),
            (vec![(other, Hit::NextLayout)], "Layout"),
        ];
        let px = 14.0 * u;
        let cap = |text: &TextEngine, s: &str| (text.measure(s, BOLD, 12.5 * u) + 16.0 * u).max(26.0 * u);
        let mut wide: Vec<f32> = list.iter().map(|(caps, l)| caps.iter().map(|(s, _)| cap(p.text, s) + 5.0 * u).sum::<f32>() + p.text.measure(t(l), MEDIUM, px) + 26.0 * u).collect();
        let gap = 10.0 * u;
        // A narrow screen keeps the first ones.
        while wide.len() > 2 && wide.iter().sum::<f32>() + gap * (wide.len() - 1) as f32 > screen.w - 40.0 * u {
            wide.pop();
        }
        let total = wide.iter().sum::<f32>() + gap * (wide.len() - 1) as f32;
        let h = 38.0 * u;
        let mut x = screen.x + (screen.w - total) * 0.5;
        let y = screen.bottom() - 54.0 * u;
        for ((caps, label), w) in list.iter().zip(&wide) {
            let r = Rect::new(x, y, *w, h);
            crate::pane(p.scene, theme, r, Corners::uniform(h * 0.5), theme.control());
            self.hits.push((r, caps[0].1));
            let mut cx = r.x + 7.0 * u;
            for (s, hit) in caps {
                let k = Rect::new(cx, r.y + (h - 26.0 * u) * 0.5, cap(p.text, s), 26.0 * u);
                crate::pane(p.scene, theme, k, Corners::uniform(k.h * 0.5), c.primary);
                centered(p.scene, p.text, p.quads, s, BOLD, 12.5 * u, k, k.y + 17.5 * u, c.on_primary);
                self.hits.push((Rect::new(k.x, r.y, k.w, h), *hit));
                cx = k.right() + 5.0 * u;
            }
            say(p.scene, p.text, p.quads, t(label), MEDIUM, px, cx + 4.0 * u, r.y + h * 0.5 + 5.0 * u, c.on_surface, r);
            x += w + gap;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, screen: Rect, look: &Look, apps: &AppIndex, icons: &mut IconCache, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene) {
        self.hits.clear();
        self.track = Rect::new(0.0, 0.0, 0.0, 0.0);
        if !self.visible() || self.cats.is_empty() {
            return;
        }
        let start = scene.cmds.len();
        let theme = look.theme;
        let c = &theme.roles;
        let u = unit(screen);
        let dark = theme.mode == leafy_core::color::Mode::Dark;

        // The desktop or the game, blurred far away.
        scene.push_glass(screen, 0.0, crate::panel_glass(theme, c.surface, 0.96));
        scene.push_solid(screen, 0.0, c.surface.with_alpha(if dark { 0.55 } else { 0.62 }));
        let key = [c.primary.r, c.primary.g, c.primary.b, c.surface.r, c.surface.g, c.surface.b, dark as u8, 0];
        if self.backdrop.as_ref().is_none_or(|b| b.key != key) {
            let (veil, wave) = pictures(c.primary, c.surface_dim.mix(Color::BLACK, if dark { 0.6 } else { 0.0 }), dark);
            self.backdrop = Some(Backdrop { key, veil: Arc::new(veil), wave: Arc::new(wave) });
        }
        let back = self.backdrop.as_ref().unwrap();
        scene.push_image(screen, 0.0, back.veil.clone());
        if self.shape == Shape::Xmb {
            let time = if look.still { 0.0 } else { self.started.map_or(0.0, |s| s.elapsed().as_secs_f32()) };
            for (y, h, speed, off) in [(0.60, 0.40, 0.016, 0.2), (0.66, 0.34, -0.023, 0.65)] {
                let x = (time * speed + off).rem_euclid(1.0) * screen.w;
                for k in [-1.0, 0.0] {
                    let from = scene.cmds.len();
                    scene.push_image(Rect::new((screen.x + x + k * screen.w).round(), screen.y + screen.h * y, screen.w, screen.h * h), 0.0, back.wave.clone());
                    scene.clip_from(from, screen);
                }
            }
        }
        if let (Shape::Ps5, Some((name, since))) = (self.shape, &self.hero) {
            // Only when the pick rests: racing past games loads nothing.
            let image = (look.still || self.now.is_some_and(|n| n.saturating_duration_since(*since) > HERO_REST)).then(|| icons.get(name)).flatten();
            if let Some(img) = image {
                let from = scene.cmds.len();
                scene.push_image(screen, 0.0, img);
                scene.push_solid(screen, 0.0, c.surface.with_alpha(0.35));
                scene.push_image(screen, 0.0, back.veil.clone());
                scene.fade_from(from, if look.still { 1.0 } else { self.hero_at.position.clamp(0.0, 1.0) });
                self.hero_here = true;
            }
        }
        let front = scene.cmds.len();
        let placed = self.place(text, screen);
        let b = body(screen, u);
        let mut p = Painter { look, apps, icons, text, quads, scene, u };
        self.header(&mut p, screen);
        let items_from = p.scene.cmds.len();
        let picked = self.pick();
        let armed = self.armed.is_some();
        match self.shape {
            Shape::Xmb => self.paint_xmb(&mut p, b, &placed),
            Shape::Ipod => self.paint_ipod(&mut p, b, &placed),
            _ => {
                for (i, r, near) in &placed.items {
                    let Some(item) = self.items().get(*i).cloned() else { continue };
                    let ring = *i == picked && !self.on_cats;
                    let one = p.scene.cmds.len();
                    match self.shape {
                        Shape::Vita => {
                            p.tile(*r, r.w * 0.5, &item, *near, ring, armed && ring);
                            let under = Rect::new(r.x + r.w * 0.5 - 80.0 * u, r.bottom(), 160.0 * u, 24.0 * u);
                            p.line(&item.label, if ring { MEDIUM } else { REGULAR }, 14.0 * u, under, r.bottom() + 20.0 * u, true, if ring { c.primary } else { c.on_surface });
                            // Pages melt away instead of crossing the tabs.
                            let page = (*i / BUBBLES.len()) as f32 - self.page_at.position;
                            p.scene.fade_from(one, 1.0 - page.abs());
                        }
                        Shape::Wii => {
                            p.tile(Rect::new(r.x, r.y, r.w, r.h), 18.0 * u, &item, *near, ring, armed && ring);
                            if matches!(item.icon, Icon::Cover(..)) {
                                // The name reads on any picture.
                                let foot = Rect::new(r.x + 8.0 * u, r.bottom() - 32.0 * u, r.w - 16.0 * u, 24.0 * u);
                                p.scene.push_solid(foot, foot.h * 0.5, c.container.with_alpha(0.85));
                            }
                            let name = Rect::new(r.x + 12.0 * u, r.y, r.w - 24.0 * u, r.h);
                            p.line(&item.label, MEDIUM, 13.5 * u, name, r.bottom() - 15.0 * u, true, if item.on { c.on_primary_container } else { c.on_surface });
                        }
                        Shape::Carousel => {
                            p.tile(*r, r.w * 0.16, &item, *near, ring, armed && ring);
                            let far = (*i as f32 - self.item_at.position).abs();
                            p.scene.fade_from(one, (1.15 - far * 0.17).clamp(0.0, 1.0));
                        }
                        _ => p.tile(*r, r.w * if self.shape == Shape::Switch { 0.06 } else { 0.18 }, &item, *near, ring, armed && ring),
                    }
                    // A bubble can be shifted away from its page.
                    self.hits.push((*r, Hit::Item(*i)));
                }
                self.around(&mut p, b, &placed);
            }
        }
        // The new category's items come in from the side it lies on.
        let k = self.swap.position;
        if k < 0.999 {
            let (dx, dy) = if self.shape == Shape::Ipod { (0.0, 0.0) } else { (self.swap_from * 60.0 * u * (1.0 - k), 0.0) };
            p.scene.transform_from(items_from, (0.0, 0.0), 1.0, dx, dy);
            p.scene.fade_from(items_from, k.clamp(0.0, 1.0));
        }
        self.footer(&mut p, screen);
        let k = self.t();
        if k < 0.999 {
            scene.transform_from(front, (screen.x + screen.w * 0.5, screen.y + screen.h * 0.5), 1.05 - 0.05 * k, 0.0, 0.0);
            scene.fade_from(start, k);
        }
        if !self.open {
            self.hits.clear();
        }
    }

    /// Titles, categories and page marks of the shapes with tiles.
    fn around(&mut self, p: &mut Painter, b: Rect, placed: &Placed) {
        let u = p.u;
        let c = &p.look.theme.roles;
        let pages = self.items().len().div_ceil(self.per_page().min(1 << 20));
        match self.shape {
            Shape::Ps5 => {
                let r = Rect::new(b.x + 40.0 * u, b.bottom() - 190.0 * u, (b.w * 0.56).max(b.w - 420.0 * u).min(b.w - 80.0 * u), 100.0 * u);
                // The picked one again, large, at the right.
                if let (Some(item), true) = (self.item().cloned(), b.w > 800.0 * u && self.hero.is_none()) {
                    let s = 210.0 * u;
                    let hero = Rect::new(b.right() - 60.0 * u - s, b.bottom() - s - 10.0 * u, s, s);
                    let from = p.scene.cmds.len();
                    p.icon(if matches!(item.icon, Icon::Glyph(_)) { middle(hero, s * 0.7, s * 0.7) } else { hero }, &item.icon, true, c.primary);
                    p.scene.fade_from(from, 0.85);
                }
                let end = self.title(p, r, false, 40.0 * u);
                if self.item().is_some_and(|i| i.value.is_none()) {
                    let label = t(if self.item().is_some_and(|i| matches!(i.act, Act::App(_) | Act::Start(_))) { "Play it" } else { "Open" });
                    let w = p.text.measure(label, MEDIUM, 18.0 * u) + 72.0 * u;
                    let go = Rect::new(r.x, end + 8.0 * u, w, 50.0 * u);
                    crate::pane(p.scene, p.look.theme, go, Corners::uniform(go.h * 0.3), c.primary);
                    centered(p.scene, p.text, p.quads, label, MEDIUM, 18.0 * u, go, go.y + 31.5 * u, c.on_primary);
                    self.hits.push((go, Hit::Ok));
                }
            }
            Shape::Switch => {
                // The name stands over its tile, as far as the screen lets it.
                if let (Some((_, r, _)), Some(item)) = (placed.items.iter().find(|i| i.0 == self.pick()), self.item().cloned()) {
                    let w = p.text.measure(&item.label, MEDIUM, 24.0 * u).min(b.w - 40.0 * u);
                    let x = (r.x + (r.w - w) * 0.5).clamp(b.x + 20.0 * u, (b.right() - 20.0 * u - w).max(b.x + 20.0 * u));
                    p.line(&item.label, MEDIUM, 24.0 * u, Rect::new(x, r.y, w + 1.0, 30.0 * u), r.y - 22.0 * u, false, c.primary);
                    let (sub, armed) = self.sub_of(&item);
                    let under = Rect::new(b.x + 40.0 * u, r.bottom(), b.w - 80.0 * u, 60.0 * u);
                    if let Some(v) = item.value {
                        let w = (380.0 * u).min(under.w);
                        self.slider(p, Rect::new(b.x + (b.w - w) * 0.5, r.bottom() + 24.0 * u, w, 26.0 * u), v);
                    } else if !sub.is_empty() {
                        p.line(&sub, REGULAR, 16.0 * u, under, r.bottom() + 38.0 * u, true, if armed { c.error } else { c.on_surface_variant });
                    }
                }
            }
            Shape::Carousel => {
                let y = placed.items.iter().map(|i| i.1.bottom()).fold(b.y, f32::max);
                self.title(p, Rect::new(b.x + 40.0 * u, y + 22.0 * u, b.w - 80.0 * u, 80.0 * u), true, 34.0 * u);
            }
            Shape::Wii if self.item().is_some_and(|i| i.value.is_some() || self.armed.is_some()) && !self.on_cats => {
                // The level of the picked channel, inside it.
                let item = self.item().cloned().unwrap();
                if let Some((_, r, _)) = placed.items.iter().find(|i| i.0 == self.pick()) {
                    if let Some(v) = item.value {
                        self.slider(p, Rect::new(r.x + 16.0 * u, r.y + 14.0 * u, r.w - 32.0 * u, 20.0 * u), v);
                    } else {
                        p.line(t("Press again to confirm"), MEDIUM, 13.0 * u, Rect::new(r.x + 8.0 * u, r.y, r.w - 16.0 * u, 30.0 * u), r.y + 24.0 * u, true, c.on_error_container);
                    }
                }
            }
            Shape::Vita if self.item().is_some_and(|i| i.value.is_some() || self.armed.is_some()) && !self.on_cats => {
                let item = self.item().cloned().unwrap();
                // On the lower part of the bubble.
                if let Some((_, r, _)) = placed.items.iter().find(|i| i.0 == self.pick()) {
                    match item.value {
                        Some(v) => self.slider(p, Rect::new(r.x + r.w * 0.16, r.bottom() - r.h * 0.26, r.w * 0.68, 16.0 * u), v),
                        None => p.line(t("Press again to confirm"), MEDIUM, 12.0 * u, Rect::new(r.x - 60.0 * u, r.y, r.w + 120.0 * u, r.h), r.y - 6.0 * u, true, c.error),
                    }
                }
            }
            _ => {}
        }
        for (i, r, near) in &placed.cats {
            let Some(cat) = self.cats.get(*i).cloned() else { continue };
            let focus = self.on_cats && *i == self.cat;
            if matches!(self.shape, Shape::Switch | Shape::Wii) {
                p.round(*r, &cat, *near, focus);
                if *i == self.cat {
                    let under = Rect::new(r.x - 60.0 * u, r.bottom(), r.w + 120.0 * u, 24.0 * u);
                    p.line(cat.label, MEDIUM, 14.0 * u, under, r.bottom() + 19.0 * u, true, c.on_surface);
                }
            } else {
                p.tab(*r, cat.label, *near, focus);
            }
            self.hits.push((*r, Hit::Cat(*i)));
        }
        if self.shape == Shape::Wii && pages > 1 {
            let page = self.pick() / self.per_page();
            let mid = b.y + (b.h - 118.0 * u) * 0.5;
            for (by, on, x, g) in [(-1, page > 0, b.x + 12.0 * u, glyph::ARROW_LEFT), (1, page + 1 < pages, b.right() - 52.0 * u, glyph::CARET_RIGHT)] {
                if on {
                    let r = Rect::new(x, mid - 34.0 * u, 40.0 * u, 68.0 * u);
                    crate::pane(p.scene, p.look.theme, r, Corners::uniform(r.w * 0.5), p.look.theme.control());
                    iconfont::draw(p.scene, p.text, middle(r, 20.0 * u, 20.0 * u), if by < 0 { glyph::ARROW_LEFT } else { g }, IconWeight::Bold, c.primary);
                    self.hits.push((r, Hit::Page(by)));
                }
            }
        }
        if pages > 1 && pages < 30 && matches!(self.shape, Shape::Vita | Shape::Wii) {
            let gap = 15.0 * u;
            for i in 0..pages {
                let k = (1.0 - (i as f32 - self.page_at.position).abs()).clamp(0.0, 1.0);
                let d = (6.0 + 4.0 * k) * u;
                let at = (i as f32 - (pages - 1) as f32 * 0.5) * gap;
                let (x, y) = if self.shape == Shape::Vita { (b.x + 26.0 * u, b.y + b.h * 0.5 + at) } else { (b.x + b.w * 0.5 + at, b.bottom() - 101.0 * u) };
                p.scene.push_solid(Rect::new(x - d * 0.5, y - d * 0.5, d, d), d * 0.5, c.on_surface_variant.with_alpha(0.45).mix(c.primary, k));
            }
        }
    }

    fn paint_xmb(&mut self, p: &mut Painter, b: Rect, placed: &Placed) {
        let u = p.u;
        let c = &p.look.theme.roles;
        let theme = p.look.theme;
        for (i, r, near) in &placed.items {
            let Some(item) = self.items().get(*i).cloned() else { continue };
            // Out of sight under the clock and over the hints.
            let far = ((r.y - b.y + r.h) / r.h).min(((b.bottom() - r.y) / r.h - 0.4) / 0.6).clamp(0.0, 1.0);
            if far <= 0.01 {
                continue;
            }
            let from = p.scene.cmds.len();
            let picked = *i == self.pick();
            let (sub, armed) = self.sub_of(&item);
            if *near > 0.01 {
                let fill = if armed { c.error_container } else { theme.control().mix(c.container_highest, 0.5) };
                crate::pane(p.scene, theme, *r, Corners::uniform(r.h * 0.3), fill.with_alpha(0.85 * near));
            }
            let s = (44.0 + 8.0 * near) * u;
            let ic = Rect::new(r.x + (r.h + 14.0 * u - s) * 0.5, r.y + (r.h - s) * 0.5, s, s);
            if !matches!(item.icon, Icon::Glyph(_)) {
                p.icon(ic, &item.icon, false, c.on_surface);
            } else {
                crate::pane(p.scene, theme, ic, Corners::uniform(s * if item.on { 0.3 } else { 0.5 }), if item.on { c.primary } else { theme.control() });
                p.icon(middle(ic, s * 0.46, s * 0.46), &item.icon, false, if item.on { c.on_primary } else { c.on_surface });
            }
            let mut room = Rect::new(r.x + r.h + 24.0 * u, r.y, r.w - r.h - 40.0 * u, r.h);
            if let Some(v) = item.value {
                let w = room.w * 0.55;
                let track = Rect::new(room.right() - w, r.y + r.h * 0.5 - 12.0 * u, w, 24.0 * u);
                self.hits.push((*r, Hit::Item(*i)));
                if picked {
                    self.slider(p, track, v);
                } else {
                    crate::widgets::slider(p.scene, track, v, theme, u);
                }
                room.w -= w + 14.0 * u;
            }
            let two = !sub.is_empty();
            p.line(&item.label, if picked { MEDIUM } else { REGULAR }, (17.0 + 2.0 * near) * u, room, r.y + if two { 29.0 } else { 40.0 } * u, false, c.on_surface);
            if two {
                p.line(&sub, REGULAR, 14.0 * u, room, r.y + 50.0 * u, false, if armed { c.error } else { c.on_surface_variant });
            }
            p.scene.fade_from(from, far * (0.72 + 0.28 * near));
            if item.value.is_none() {
                self.hits.push((*r, Hit::Item(*i)));
            }
        }
        for (i, r, near) in &placed.cats {
            let Some(cat) = self.cats.get(*i).cloned() else { continue };
            p.round(*r, &cat, *near, false);
            let under = Rect::new(r.x - 40.0 * u, r.bottom(), r.w + 80.0 * u, 30.0 * u);
            let label = c.on_surface.with_alpha(0.35 + 0.65 * near);
            p.line(cat.label, if *near > 0.5 { MEDIUM } else { REGULAR }, 15.0 * u, under, r.bottom() + 22.0 * u, true, label);
            self.hits.push((*r, Hit::Cat(*i)));
        }
    }

    /// Like the iPod's menu: a list one steps into, and beside it a large
    /// picture of what is picked, standing on a mirror.
    fn paint_ipod(&mut self, p: &mut Painter, b: Rect, placed: &Placed) {
        let u = p.u;
        let theme = p.look.theme;
        let c = &theme.roles;
        let (list, side) = Self::halves(b, u);
        let title = if self.on_cats { "LeafyUI" } else { self.cats[self.cat].label };
        let mut x = list.x;
        if !self.on_cats {
            let back = Rect::new(list.x, b.y, 34.0 * u, 34.0 * u);
            crate::pane(p.scene, theme, back, Corners::uniform(back.h * 0.5), theme.control());
            iconfont::draw(p.scene, p.text, middle(back, 16.0 * u, 16.0 * u), glyph::ARROW_LEFT, IconWeight::Bold, c.on_surface);
            self.hits.push((back, Hit::Back));
            x = back.right() + 12.0 * u;
        }
        p.line(title, BOLD, 24.0 * u, Rect::new(x, b.y, list.right() - x, 34.0 * u), b.y + 25.0 * u, false, c.on_surface);
        for (i, r, on) in placed.cats.iter().chain(&placed.items) {
            // A row on its way out melts at the edge.
            let out = ((list.y - r.y).max(r.bottom() - list.bottom()) / r.h).clamp(0.0, 1.0);
            if out >= 0.99 {
                continue;
            }
            let from = p.scene.cmds.len();
            let on = *on > 0.5;
            let (label, value, armed) = if self.on_cats {
                (self.cats[*i].label.to_string(), None, false)
            } else {
                let item = &self.items()[*i];
                let (sub, armed) = self.sub_of(item);
                let short = matches!(item.act, Act::Toggle(_) | Act::PadMouse | Act::PadPause | Act::Slider(_) | Act::Layout);
                (if armed { sub.clone() } else { item.label.clone() }, short.then_some(sub), armed)
            };
            let fill = if armed { c.error } else if on { c.primary } else { theme.control() };
            crate::pane(p.scene, theme, *r, Corners::uniform(r.h * if on { 0.3 } else { 0.5 }), fill);
            let ink = if armed { c.on_error } else if on { c.on_primary } else { c.on_surface };
            let mut room = Rect::new(r.x + 22.0 * u, r.y, r.w - 44.0 * u, r.h);
            let base = r.y + r.h * 0.5 + 6.0 * u;
            if self.on_cats {
                room.w -= 24.0 * u;
                iconfont::draw(p.scene, p.text, Rect::new(r.right() - 36.0 * u, r.y + r.h * 0.5 - 8.0 * u, 16.0 * u, 16.0 * u), glyph::CARET_RIGHT, IconWeight::Bold, ink);
            }
            if let Some(v) = value {
                let w = p.text.measure(&v, REGULAR, 15.0 * u);
                say(p.scene, p.text, p.quads, &v, REGULAR, 15.0 * u, room.right() - w, base, ink, *r);
                room.w -= w + 14.0 * u;
            }
            p.line(&label, if on { MEDIUM } else { REGULAR }, 17.0 * u, room, base, false, ink);
            p.scene.fade_from(from, 1.0 - out);
            self.hits.push((*r, if self.on_cats { Hit::Cat(*i) } else { Hit::Item(*i) }));
        }
        let level = if self.on_cats { None } else { self.item().and_then(|i| i.value) };
        let Some(side) = side else {
            if let Some(v) = level {
                self.slider(p, Rect::new(list.x, list.bottom() - 10.0 * u, list.w, 26.0 * u), v);
            }
            return;
        };
        let s = (side.w * 0.78).min(side.h * 0.68);
        let at = Rect::new(side.x + (side.w - s) * 0.5, side.y + (side.h - s * 1.3) * 0.5, s, s);
        // In the main menu: the first game, as the iPod showed an album.
        let item = if self.on_cats { self.cats[self.cat].items.first().filter(|i| !matches!(i.icon, Icon::Glyph(_))).cloned() } else { self.item().cloned() };
        let item = item.unwrap_or_else(|| Item { act: Act::Return, label: String::new(), sub: String::new(), icon: Icon::Glyph(self.cats[self.cat].glyph), on: false, value: None });
        let from = p.scene.cmds.len();
        p.scene.push_shadow_off(at, 14.0 * u, s * 0.08, Color::BLACK.with_alpha(0.4), 34.0 * u);
        let plain = Item { value: None, ..item };
        p.tile(at, s * 0.08, &plain, 1.0, false, false);
        // The mirror: the same tile again below, almost gone.
        let foot = p.scene.cmds.len();
        let under = Rect::new(at.x, at.bottom() + 6.0 * u, s, s * 0.2);
        p.tile(Rect::new(at.x, under.y, s, s), s * 0.08, &plain, 1.0, false, false);
        p.scene.clip_from(foot, under);
        p.scene.fade_from(foot, 0.16);
        let _ = from;
        if let Some(v) = level {
            self.slider(p, Rect::new(at.x, under.y + 24.0 * u, s, 26.0 * u), v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console(shape: Shape) -> Console {
        let items = |n: usize| (0..n).map(|i| Item { act: Act::App(i), label: format!("App {i}"), sub: String::new(), icon: Icon::App(i), on: false, value: None }).collect::<Vec<_>>();
        let mut set = items(6);
        set[0] = Item { act: Act::Slider(Kind::Vol), label: "Volume".into(), sub: String::new(), icon: Icon::Glyph(glyph::SUN), on: false, value: Some(0.5) };
        set[5].act = Act::Power(PowerAction::Reboot);
        let mut c = Console::default();
        c.cols = 4;
        c.rows = 6;
        c.show(shape, vec![Cat { label: "Games", glyph: 'a', items: items(27) }, Cat { label: "Settings", glyph: 'b', items: set }, Cat { label: "Power", glyph: 'c', items: items(1) }]);
        c
    }

    #[test]
    fn every_item_and_category_can_be_reached_with_the_pad() {
        for shape in Shape::ALL {
            let mut seen = std::collections::HashSet::new();
            let mut c = console(shape);
            let mut todo = vec![(c.cat, c.sel.clone(), c.on_cats)];
            while let Some(state) = todo.pop() {
                if !seen.insert(state.clone()) || seen.len() > 6000 {
                    continue;
                }
                for step in 0..5 {
                    (c.cat, c.sel, c.on_cats, c.adjusting) = (state.0, state.1.clone(), state.2, false);
                    if step == 4 {
                        if c.on_cats {
                            c.ok(Instant::now());
                        }
                    } else {
                        c.nav([Dir::Up, Dir::Down, Dir::Left, Dir::Right][step]);
                    }
                    // One category's picks at a time keep the search small.
                    let cat = c.cat;
                    for (i, s) in c.sel.iter_mut().enumerate() {
                        if i != cat {
                            *s = 0;
                        }
                    }
                    todo.push((c.cat, c.sel.clone(), c.on_cats));
                }
            }
            for (cat, n) in [(0, 27), (1, 6), (2, 1)] {
                for i in 0..n {
                    assert!(seen.iter().any(|s| s.0 == cat && s.1[cat] == i && !s.2), "{shape:?}: item {i} of {cat}");
                }
            }
        }
    }

    #[test]
    fn the_picked_one_is_on_screen_in_every_layout() {
        let text = TextEngine::new(512);
        for shape in Shape::ALL {
            for (w, h) in [(1368.0, 912.0), (660.0, 840.0), (1920.0, 1080.0), (900.0, 520.0)] {
                let screen = Rect::new(0.0, 0.0, w, h);
                let mut c = console(shape);
                c.on_cats = false;
                for i in 0..27 {
                    c.place(&text, screen);
                    c.select(i);
                    c.settle();
                    let placed = c.place(&text, screen);
                    let (_, r, near) = placed.items.iter().find(|p| p.0 == i).copied().unwrap_or_else(|| panic!("{shape:?} {w}×{h}: item {i} is not there"));
                    assert!(near > 0.99 && r.x >= -0.5 && r.y >= -0.5 && r.right() <= w + 0.5 && r.bottom() <= h - 54.0 * unit(screen) + 0.5, "{shape:?} {w}×{h} item {i}: {r:?}");
                }
            }
        }
    }

    #[test]
    fn dangerous_things_ask_twice_and_sliders_are_turned() {
        let now = Instant::now();
        let mut c = console(Shape::Ps5);
        c.step_cat(1);
        assert_eq!(c.ok(now), Event::None);
        assert!(c.adjusting);
        assert_eq!(c.nav(Dir::Right), Event::Set(Kind::Vol, 0.55));
        assert_eq!(c.back(), Event::None);
        assert!(!c.adjusting && c.open);
        c.select(5);
        assert_eq!(c.ok(now), Event::None);
        assert_eq!(c.ok(now + Duration::from_secs(9)), Event::None, "the first press is long ago");
        assert_eq!(c.ok(now + Duration::from_secs(10)), Event::Run(Act::Power(PowerAction::Reboot)));
        assert_eq!(c.back(), Event::Close);
        // Moving on takes the question back.
        c.ok(now);
        c.nav(Dir::Left);
        assert!(c.armed.is_none());
    }

    #[test]
    fn newer_facts_keep_the_pick() {
        let mut c = console(Shape::Xmb);
        c.select(3);
        let mut cats = c.cats.clone();
        assert!(!c.refresh(cats.clone()));
        cats[0].items.insert(0, Item { act: Act::Shot, label: "New".into(), sub: String::new(), icon: Icon::Glyph('x'), on: false, value: None });
        assert!(c.refresh(cats.clone()));
        assert_eq!(c.item().unwrap().act, Act::App(3));
        cats.remove(0);
        assert!(c.refresh(cats));
        assert!(c.item().is_some() && c.sel.len() == c.cats.len());
    }
}
