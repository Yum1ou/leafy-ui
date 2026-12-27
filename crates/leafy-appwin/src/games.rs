//! Two of Glitter's games: the cookie clicker and the aim trainer.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{Hits, Rng, Scroll};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::png::Image;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn load(name: &str) -> Option<J> {
    json::parse(&std::fs::read_to_string(leafy_core::paths::data_dir().join(name)).ok()?)
}

pub fn store(name: &str, j: &J) {
    let dir = leafy_core::paths::data_dir();
    if !cfg!(test) && std::fs::create_dir_all(&dir).is_ok() {
        let _ = leafy_core::fsio::save(&dir.join(name), j.to_json().as_bytes());
    }
}

// ---------------------------------------------------------------- cookies

/// (id, name, first price, cookies a second)
const BUILDINGS: [(&str, &str, f64, f64); 8] = [
    ("screw", "Cookie", 15.0, 0.1),
    ("cog", "Cog", 100.0, 1.0),
    ("crank", "Crank", 1100.0, 8.0),
    ("motor", "Engine", 12e3, 47.0),
    ("factory", "Factory", 130e3, 260.0),
    ("reactor", "Reactor", 1.4e6, 1400.0),
    ("portal", "Portal", 2e7, 7800.0),
    ("time", "Time machine", 3.3e8, 44e3),
];

#[derive(Clone, Copy, PartialEq)]
enum Boost {
    /// A building makes twice as much.
    Building(usize),
    Click,
    /// A click also gives 1% of a second's production.
    Percent,
    All(f64),
    Gold,
    GoldPower,
    Offline,
}

#[derive(Clone)]
struct Upgrade {
    id: String,
    name: String,
    cost: f64,
    /// Building and how many of it.
    need: (usize, u32),
    boost: Boost,
}

fn upgrades() -> Vec<Upgrade> {
    let mut out = Vec::new();
    let up = |id: String, name: String, cost: f64, need: (usize, u32), boost: Boost| Upgrade { id, name, cost, need, boost };
    for (b, building) in BUILDINGS.iter().enumerate() {
        for (n, k, name) in [(1, 10.0, "Grease"), (10, 100.0, "Titanium"), (25, 1e3, "Quantum"), (50, 1e4, "Diamond"), (100, 1e5, "Infinite"), (150, 1e6, "Cosmic")] {
            out.push(up(format!("{}{n}", building.0), format!("{}: {}", t(building.1), t(name).to_lowercase()), building.2 * k, (b, n), Boost::Building(b)));
        }
    }
    let mut i = 0;
    let mut more = |list: &[(u32, f64, &str)], b: usize, kind: &str, boost: &dyn Fn(usize) -> Boost| {
        for (j, (n, cost, name)) in list.iter().enumerate() {
            out.push(up(format!("{kind}{i}"), t(name).to_string(), *cost, (b, *n), boost(j)));
            i += 1;
        }
    };
    more(&[(0, 100.0, "Stronger finger"), (0, 500.0, "Steel finger"), (10, 5e3, "Hydraulic finger"), (25, 5e4, "Atomic finger"), (50, 5e5, "Quantum finger"), (75, 5e6, "Finger from two dimensions"), (100, 5e7, "Finger of a deity"), (150, 5e8, "Finger of space-time")], 1, "click", &|_| Boost::Click);
    more(&[(5, 2000.0, "Teamwork"), (25, 2e5, "Finger with the power of factories"), (75, 2e7, "Finger on steroids"), (125, 2e9, "The perfect finger")], 0, "pct", &|_| Boost::Percent);
    let all = [1.1, 1.1, 1.15, 1.2, 1.25, 1.5];
    more(
        &[(10, 1500.0, "Good greasing"), (25, 25e3, "Line optimisation"), (50, 4e5, "Automation"), (100, 8e6, "Artificial intelligence"), (200, 2e8, "Self-replication"), (300, 5e9, "Cookie universe")],
        1,
        "glob",
        &|j| Boost::All(all[j]),
    );
    out.push(up("gold1".into(), t("Golden magnet").into(), 5e4, (1, 20), Boost::Gold));
    out.push(up("gold2".into(), t("Golden thread").into(), 5e6, (4, 10), Boost::GoldPower));
    out.push(up("off1".into(), t("Night shift").into(), 2e5, (3, 5), Boost::Offline));
    out
}

fn describe(b: Boost) -> String {
    match b {
        Boost::Building(i) => format!("{} · ×2", t(BUILDINGS[i].1)),
        Boost::Click => t("A click gives twice as much").into(),
        Boost::Percent => t("A click also gives 1% of a second's production").into(),
        Boost::All(m) => format!("{} ×{m}", t("Everything makes")),
        Boost::Gold => t("Golden cookies come twice as often").into(),
        Boost::GoldPower => t("Golden cookies give three times more").into(),
        Boost::Offline => t("Works at full speed while you are away").into(),
    }
}

/// 1.25 M, 340 K…
fn short(mut v: f64) -> String {
    if v < 1000.0 {
        return if v < 10.0 && v.fract() > 0.04 { format!("{v:.1}") } else { format!("{}", v.floor()) };
    }
    let units = ["K", "M", "G", "T", "P", "E", "Z"];
    let mut i = 0;
    v /= 1000.0;
    while v >= 1000.0 && i + 1 < units.len() {
        v /= 1000.0;
        i += 1;
    }
    let digits = if v < 10.0 { 2 } else if v < 100.0 { 1 } else { 0 };
    format!("{v:.digits$} {}", units[i])
}

#[derive(Default)]
struct Bakery {
    have: f64,
    total: f64,
    clicks: u64,
    owned: [u32; 8],
    bought: Vec<String>,
}

impl Bakery {
    fn price(&self, b: usize) -> f64 {
        (BUILDINGS[b].2 * 1.15f64.powi(self.owned[b] as i32)).ceil()
    }
    fn has(&self, ups: &[Upgrade], want: impl Fn(Boost) -> bool) -> usize {
        ups.iter().filter(|u| want(u.boost) && self.bought.contains(&u.id)).count()
    }
    fn each(&self, ups: &[Upgrade], b: usize) -> f64 {
        BUILDINGS[b].3 * 2f64.powi(self.has(ups, |x| x == Boost::Building(b)) as i32)
    }
    fn per_second(&self, ups: &[Upgrade]) -> f64 {
        let all: f64 = ups.iter().filter(|u| self.bought.contains(&u.id)).filter_map(|u| if let Boost::All(m) = u.boost { Some(m) } else { None }).product();
        (0..8).map(|b| self.owned[b] as f64 * self.each(ups, b)).sum::<f64>() * all
    }
    fn per_click(&self, ups: &[Upgrade]) -> f64 {
        2f64.powi(self.has(ups, |x| x == Boost::Click) as i32) + self.per_second(ups) * (0.01 + 0.01 * self.has(ups, |x| x == Boost::Percent) as f64)
    }
    fn open(&self, u: &Upgrade) -> bool {
        !self.bought.contains(&u.id) && self.owned[u.need.0] >= u.need.1
    }
    fn earn(&mut self, v: f64) {
        self.have += v;
        self.total += v;
    }
}

#[derive(Clone, Copy)]
enum CookieHit {
    Cookie,
    Gold,
    Tab(usize),
    Building(usize),
    Upgrade(usize),
}

pub struct Cookie {
    b: Bakery,
    ups: Vec<Upgrade>,
    tab: usize,
    away: f64,
    last: Instant,
    saved: Instant,
    hits: Hits<CookieHit>,
    scroll: Scroll,
    /// Floating "+N": where, when, what.
    pops: Vec<(f32, f32, Instant, String)>,
    image: Option<(u32, Color, Arc<Image>)>,
    /// The golden cookie: until when, and where on the left side (0..1).
    gold: Option<(Instant, f32, f32)>,
    gold_next: Instant,
    rng: Rng,
}

impl Cookie {
    pub fn new() -> Cookie {
        let mut c = Cookie {
            b: Bakery::default(),
            ups: upgrades(),
            tab: 0,
            away: 0.0,
            last: Instant::now(),
            saved: Instant::now(),
            hits: Hits::new(),
            scroll: Scroll::default(),
            pops: Vec::new(),
            image: None,
            gold: None,
            gold_next: Instant::now() + Duration::from_secs(75),
            rng: Rng::new(),
        };
        if let Some(j) = load("cookies.json") {
            let n = |k: &str| j.get(k).and_then(J::num).unwrap_or(0.0);
            c.b.have = n("have");
            c.b.total = n("total");
            c.b.clicks = n("clicks") as u64;
            for (i, b) in BUILDINGS.iter().enumerate() {
                c.b.owned[i] = j.get("owned").and_then(|o| o.get(b.0)).and_then(J::num).unwrap_or(0.0) as u32;
            }
            c.b.bought = j.get("bought").and_then(J::arr).map(|a| a.iter().filter_map(|v| v.str().map(str::to_string)).collect()).unwrap_or_default();
            let away = (now_s() - n("t")).clamp(0.0, 8.0 * 3600.0);
            if n("t") > 0.0 && away > 60.0 {
                let k = if c.b.has(&c.ups, |b| b == Boost::Offline) > 0 { 1.0 } else { 0.5 };
                c.away = c.b.per_second(&c.ups) * away * k;
                c.b.earn(c.away);
            }
        }
        c
    }

    fn save(&mut self) {
        self.saved = Instant::now();
        let owned = J::obj_from(BUILDINGS.iter().enumerate().map(|(i, b)| (b.0, J::Num(self.b.owned[i] as f64))));
        store(
            "cookies.json",
            &J::obj_from([
                ("have", J::Num(self.b.have)),
                ("total", J::Num(self.b.total)),
                ("clicks", J::Num(self.b.clicks as f64)),
                ("owned", owned),
                ("bought", J::Arr(self.b.bought.iter().map(J::s).collect())),
                ("t", J::Num(now_s())),
            ]),
        );
    }

    fn pop(&mut self, x: f32, y: f32, v: f64) {
        self.pops.push((x, y, Instant::now(), format!("+{}", short(v))));
    }
}

fn now_s() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The Material 3 "cookie": a nine-lobed circle with chocolate chips.
fn cookie_image(px: u32, color: Color) -> Image {
    let r = px as f32 * 0.5;
    let chips = [(-0.38, -0.3, 0.09), (0.2, -0.48, 0.07), (0.45, 0.05, 0.1), (-0.05, 0.1, 0.075), (-0.45, 0.28, 0.085), (0.18, 0.5, 0.08), (-0.2, -0.62, 0.05), (0.6, -0.3, 0.05), (-0.62, -0.02, 0.05)];
    let dark = color.mix(Color::BLACK, 0.45);
    let mut rgba = vec![0; (px * px * 4) as usize];
    for y in 0..px {
        for x in 0..px {
            let (dx, dy) = (x as f32 + 0.5 - r, y as f32 + 0.5 - r);
            let edge = r * (0.92 + 0.055 * (dy.atan2(dx) * 9.0).cos());
            let cover = (edge - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
            if cover == 0.0 {
                continue;
            }
            let chip = chips.iter().map(|(cx, cy, cr)| (cr * r - (dx - cx * r).hypot((dy - cy * r) * 1.2) + 0.5).clamp(0.0, 1.0)).fold(0.0, f32::max);
            let c = color.mix(dark, chip);
            let i = ((y * px + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[c.r, c.g, c.b, (cover * 255.0) as u8]);
        }
    }
    Image { width: px, height: px, rgba }
}

impl App for Cookie {
    fn app_id(&self) -> &'static str {
        "leafy-cookie"
    }
    fn title(&self) -> String {
        t("Cookie clicker").into()
    }
    fn size(&self) -> (u32, u32) {
        (980, 640)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        // A narrow window: the cookie above, the shop below.
        let tall = area.w < 640.0 * s;
        let left = if tall { Rect::new(area.x, area.y, area.w, area.h * 0.45) } else { Rect::new(area.x, area.y, area.w * 0.5, area.h) };
        let shop = if tall { Rect::new(area.x + 12.0 * s, left.bottom(), area.w - 24.0 * s, area.h * 0.55 - 12.0 * s) } else { Rect::new(left.right(), area.y + 16.0 * s, area.w * 0.5 - 16.0 * s, area.h - 32.0 * s) };
        let line = |ui: &mut Ui, text: &str, px: f32, y: f32, color: Color| ui::label_centered(ui, text, if px > 20.0 { ui::BOLD } else { ui::REGULAR }, px, Rect::new(left.x, y, left.w, px * 1.4 * s), color);
        let top = left.y + if tall { 6.0 } else { 24.0 } * s;
        let big = if tall { 30.0 } else { 46.0 };
        line(ui, &short(self.b.have), big, top, c.on_surface);
        let ps = format!("{}{}", t("per second: "), short(self.b.per_second(&self.ups)));
        line(ui, &ps, 14.0, top + (big * 1.4 + 2.0) * s, c.on_surface_variant);

        let d = (left.w - 60.0 * s).min(left.h - if tall { 100.0 } else { 220.0 } * s).min(330.0 * s).max(60.0 * s);
        let cy = left.y + left.h * 0.5 + if tall { 24.0 } else { 20.0 } * s;
        let rest = Rect::new(left.x + (left.w - d) * 0.5, cy - d * 0.5, d, d);
        self.hits.add(rest, CookieHit::Cookie);
        let k = ui.press_scale("cookie", rest);
        let px = d.round() as u32;
        if self.image.as_ref().map(|(p, col, _)| (*p, *col)) != Some((px, c.primary)) {
            self.image = Some((px, c.primary, Arc::new(cookie_image(px, c.primary))));
        }
        if let Some((_, _, img)) = &self.image {
            ui.scene.push_image(ui::scaled(rest, k), 0.0, img.clone());
        }
        let mut foot = format!("{}{}   ·   {}{}", t("Clicks: "), self.b.clicks, t("In all: "), short(self.b.total));
        if self.away > 0.0 {
            foot += &format!("   ·   {}{}", t("While you were away: +"), short(self.away));
        }
        if !tall {
            line(ui, &foot, 12.0, left.bottom() - 34.0 * s, c.on_surface_variant);
        }
        if let Some((_, gx, gy)) = self.gold {
            let r = Rect::new(left.x + gx * left.w - 28.0 * s, left.y + gy * left.h - 28.0 * s, 56.0 * s, 56.0 * s);
            let d = ui::scaled(r, ui.press_scale("gold", r));
            ui.scene.push_solid(d, d.h * 0.5, Color::rgb(255, 236, 170));
            ui.scene.push_solid(ui::scaled(d, 0.9), d.h * 0.45, Color::rgb(245, 197, 66));
            ui::icon(ui, d, glyph::STAR, 24.0, Color::rgb(90, 61, 0));
            self.hits.add(r, CookieHit::Gold);
        }
        for (x, y, at, text) in &self.pops {
            let e = at.elapsed().as_secs_f32() / 0.8;
            let rise = (1.0 - (1.0 - e.min(1.0)).powi(3)) * 90.0 * s;
            ui::label_centered(ui, text, ui::BOLD, 22.0, Rect::new(x - 100.0 * s, y - 34.0 * s - rise, 200.0 * s, 30.0 * s), c.on_surface.with_alpha((1.0 - e).max(0.0)));
        }

        ui::pane(ui.scene, ui.theme, shop, leafy_render::Corners::uniform(28.0 * s), ui.theme.card());
        let tabs = Rect::new(shop.x + 14.0 * s, shop.y + 14.0 * s, shop.w - 28.0 * s, 40.0 * s);
        for (i, r) in ui::segmented(ui, "tab", tabs, &[(t("Buildings"), glyph::SQUARES_FOUR), (t("Upgrades"), glyph::STAR)], self.tab).into_iter().enumerate() {
            self.hits.add(r, CookieHit::Tab(i));
        }
        let list = Rect::new(tabs.x, tabs.bottom() + 12.0 * s, tabs.w, shop.bottom() - tabs.bottom() - 24.0 * s);
        let rows: Vec<(String, String, String, f64, CookieHit)> = if self.tab == 0 {
            (0..8)
                .map(|i| {
                    let price = self.b.price(i);
                    (t(BUILDINGS[i].1).to_string(), format!("{}{}   ·   +{}/s", t("Price: "), short(price), short(self.b.each(&self.ups, i))), self.b.owned[i].to_string(), price, CookieHit::Building(i))
                })
                .collect()
        } else {
            self.ups.iter().enumerate().filter(|(_, u)| self.b.open(u)).map(|(i, u)| (u.name.clone(), format!("{}   ·   {}", describe(u.boost), short(u.cost)), String::new(), u.cost, CookieHit::Upgrade(i))).collect()
        };
        let (row_h, gap) = (62.0 * s, 4.0 * s);
        self.scroll.fit(list, rows.len() as f32 * (row_h + gap));
        let start = ui.scene.cmds.len();
        let n = rows.len();
        for (i, (name, sub, count, cost, hit)) in rows.into_iter().enumerate() {
            let r = Rect::new(list.x, list.y + i as f32 * (row_h + gap) - self.scroll.at, list.w, row_h);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            let can = self.b.have >= cost;
            let a = if can { 1.0 } else { 0.55 };
            let hov = if can && ui.hovered(list) { ui.hover_mix(&format!("row{i}"), r) } else { 0.0 };
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 24.0 * s, 8.0 * s), ui.theme.card().with_alpha(0.55 * a).mix(c.primary_container, hov));
            let max = r.w - 110.0 * s;
            let sub = ui::fit(ui, &sub, ui::REGULAR, 12.0, max);
            ui::label(ui, &name, ui::BOLD, 15.0, r.x + 18.0 * s, r.y + 22.0 * s, c.on_surface.with_alpha(a), list);
            ui::label(ui, &sub, ui::REGULAR, 12.0, r.x + 18.0 * s, r.y + 43.0 * s, c.on_surface_variant.with_alpha(a), list);
            if !count.is_empty() {
                let w = ui.text.measure(&count, ui::BOLD, 24.0 * s);
                ui::label(ui, &count, ui::BOLD, 24.0, r.right() - 20.0 * s - w, r.y + r.h * 0.5, c.on_surface.with_alpha(0.6 * a), list);
            }
            self.hits.add_in(r, list, hit);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);
        if n == 0 {
            ui::label_centered(ui, t("Nothing yet. More buildings unlock upgrades."), ui::REGULAR, 14.0, Rect::new(list.x, list.y, list.w, 80.0 * s), c.on_surface_variant);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            // The cookie counts at the press, the shop at the release.
            Ev::Down { x, y, button } if *button == BTN_LEFT => match self.hits.at(*x, *y) {
                Some(CookieHit::Cookie) => {
                    let v = self.b.per_click(&self.ups);
                    self.b.earn(v);
                    self.b.clicks += 1;
                    self.pop(*x, *y, v);
                }
                Some(CookieHit::Gold) => {
                    let k = if self.b.has(&self.ups, |b| b == Boost::GoldPower) > 0 { 3.0 } else { 1.0 };
                    let v = (self.b.per_second(&self.ups) * 90.0).max(self.b.per_click(&self.ups) * 60.0).max(13.0) * k;
                    self.b.earn(v);
                    self.gold = None;
                    self.pop(*x, *y, v);
                }
                _ => {}
            },
            Ev::Up { x, y, .. } if !self.scroll.dragged() => match self.hits.at(*x, *y) {
                Some(CookieHit::Tab(i)) => {
                    self.tab = i;
                    self.scroll.at = 0.0;
                }
                Some(CookieHit::Building(i)) => {
                    let p = self.b.price(i);
                    if self.b.have >= p {
                        self.b.have -= p;
                        self.b.owned[i] += 1;
                    }
                }
                Some(CookieHit::Upgrade(i)) => {
                    let (cost, id) = (self.ups[i].cost, self.ups[i].id.clone());
                    if self.b.have >= cost && self.b.open(&self.ups[i]) {
                        self.b.have -= cost;
                        self.b.bought.push(id);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        cx.redraw();
    }

    fn animating(&self) -> bool {
        !self.pops.is_empty()
    }
    fn tick(&mut self, _dt: f32) {
        self.pops.retain(|p| p.2.elapsed() < Duration::from_millis(800));
    }
    fn wakeup(&self) -> Option<Duration> {
        Some(Duration::from_millis(250))
    }
    fn poll(&mut self) -> bool {
        let dt = self.last.elapsed().as_secs_f64();
        self.last = Instant::now();
        let per = self.b.per_second(&self.ups);
        let before = short(self.b.have);
        self.b.earn(per * dt);
        if self.saved.elapsed() > Duration::from_secs(30) {
            self.save();
        }
        let mut changed = short(self.b.have) != before;
        if self.gold.is_some_and(|g| Instant::now() > g.0) {
            self.gold = None;
            changed = true;
        }
        if Instant::now() > self.gold_next {
            let k = if self.b.has(&self.ups, |b| b == Boost::Gold) > 0 { 0.5 } else { 1.0 };
            self.gold_next = Instant::now() + Duration::from_secs_f32((60.0 + 90.0 * self.rng.next()) * k);
            self.gold = Some((Instant::now() + Duration::from_secs(12), 0.1 + 0.8 * self.rng.next(), 0.15 + 0.7 * self.rng.next()));
            changed = true;
        }
        changed
    }
    fn closing(&mut self) {
        self.save();
    }
}

// -------------------------------------------------------------------- aim

const MODES: [(&str, &str, &str); 3] = [
    ("grid", "Gridshot", "Three targets at once. A hit one goes, a new one comes."),
    ("reflex", "Reflex", "One target that shrinks fast. Hit it before it is gone."),
    ("track", "Tracking", "Keep the pointer on the moving target as long as you can."),
];
const ROUND: f32 = 30.0;

#[derive(Clone)]
struct Target {
    /// 0..1 of the field; the radius in unscaled px.
    x: f32,
    y: f32,
    r: f32,
    born: Instant,
    v: (f32, f32),
}

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Menu,
    Play,
    End,
}

pub struct Aim {
    phase: Phase,
    mode: usize,
    left: f32,
    score: f32,
    on: u32,
    off: u32,
    reacts: Vec<f32>,
    targets: Vec<Target>,
    best: BTreeMap<String, f64>,
    field: Rect,
    scale: f32,
    pointer: (f32, f32),
    hits: Hits<usize>,
    rng: Rng,
}

impl Aim {
    pub fn new() -> Aim {
        let best = load("aim.json").and_then(|j| j.obj().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.num()?))).collect())).unwrap_or_default();
        Aim {
            phase: Phase::Menu,
            mode: 0,
            left: ROUND,
            score: 0.0,
            on: 0,
            off: 0,
            reacts: Vec::new(),
            targets: Vec::new(),
            best,
            field: Rect::new(0.0, 0.0, 800.0, 500.0),
            scale: 1.0,
            pointer: (-100.0, -100.0),
            hits: Hits::new(),
            rng: Rng::new(),
        }
    }

    fn start(&mut self, mode: usize) {
        *self = Aim { mode, phase: Phase::Play, best: std::mem::take(&mut self.best), field: self.field, scale: self.scale, pointer: self.pointer, ..Aim::blank() };
        for _ in 0..if mode == 0 { 3 } else { 1 } {
            self.spawn();
        }
    }

    fn blank() -> Aim {
        Aim { phase: Phase::Menu, mode: 0, left: ROUND, score: 0.0, on: 0, off: 0, reacts: Vec::new(), targets: Vec::new(), best: BTreeMap::new(), field: Rect::default(), scale: 1.0, pointer: (0.0, 0.0), hits: Hits::new(), rng: Rng::new() }
    }

    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.field.x + x * self.field.w, self.field.y + y * self.field.h)
    }

    fn spawn(&mut self) {
        let mut p = (0.5, 0.5);
        for _ in 0..12 {
            p = (0.08 + self.rng.next() * 0.84, 0.1 + self.rng.next() * 0.8);
            let (x, y) = self.at(p.0, p.1);
            if self.targets.iter().all(|o| { let q = self.at(o.x, o.y); (q.0 - x).hypot(q.1 - y) > 110.0 * self.scale }) {
                break;
            }
        }
        let a = self.rng.next() * std::f32::consts::TAU;
        let v = if self.mode == 2 { (a.cos() * 0.22, a.sin() * 0.3) } else { (0.0, 0.0) };
        self.targets.push(Target { x: p.0, y: p.1, r: [34.0, 46.0, 42.0][self.mode], born: Instant::now(), v });
    }

    fn radius(&self, o: &Target) -> f32 {
        let k = if self.mode == 1 { 1.0 - 0.6 * (o.born.elapsed().as_secs_f32() / 0.95).min(1.0) } else { 1.0 };
        o.r * k * self.scale
    }

    fn shoot(&mut self, x: f32, y: f32) {
        if self.phase != Phase::Play || self.mode == 2 || !self.field.contains(x, y) {
            return;
        }
        let hit = self.targets.iter().position(|o| {
            let q = self.at(o.x, o.y);
            (q.0 - x).hypot(q.1 - y) <= self.radius(o) + 4.0 * self.scale
        });
        match hit {
            Some(i) => {
                let o = self.targets.remove(i);
                self.on += 1;
                self.score += if self.mode == 1 { 100.0 + o.r * 2.0 } else { 100.0 };
                self.reacts.push(o.born.elapsed().as_secs_f32() * 1000.0);
                self.spawn();
            }
            None => {
                self.off += 1;
                self.score = (self.score - 20.0).max(0.0);
            }
        }
    }

    fn accuracy(&self) -> u32 {
        (self.on * 100).checked_div(self.on + self.off).unwrap_or(0)
    }
    fn reaction(&self) -> f32 {
        // An empty float sum is -0.
        self.reacts.iter().fold(0.0, |a, b| a + b) / self.reacts.len().max(1) as f32
    }
    fn record(&self, mode: usize) -> f64 {
        self.best.get(MODES[mode].0).copied().unwrap_or(0.0)
    }

    fn step(&mut self, dt: f32) {
        self.left -= dt;
        if self.left <= 0.0 {
            self.left = 0.0;
            self.phase = Phase::End;
            if self.score as f64 > self.record(self.mode) {
                self.best.insert(MODES[self.mode].0.into(), self.score.round() as f64);
                store("aim.json", &J::Obj(self.best.iter().map(|(k, v)| (k.clone(), J::Num(*v))).collect()));
            }
            return;
        }
        if self.mode == 1 && self.targets.first().is_some_and(|o| o.born.elapsed() > Duration::from_millis(950)) {
            self.off += 1;
            self.targets.clear();
            self.spawn();
        }
        if self.mode == 2 && !self.targets.is_empty() {
            let (turn, a, sp) = (self.rng.next() < dt * 0.8, (self.rng.next() - 0.5) * 1.6, 0.2 + self.rng.next() * 0.2);
            let o = &mut self.targets[0];
            o.x += o.v.0 * dt;
            o.y += o.v.1 * dt;
            if o.x < 0.06 || o.x > 0.94 {
                o.v.0 = -o.v.0;
                o.x = o.x.clamp(0.06, 0.94);
            }
            if o.y < 0.1 || o.y > 0.9 {
                o.v.1 = -o.v.1;
                o.y = o.y.clamp(0.1, 0.9);
            }
            if turn {
                let a = o.v.1.atan2(o.v.0) + a;
                o.v = (a.cos() * sp, a.sin() * sp * 1.2);
            }
            let (o, p) = (self.targets[0].clone(), self.pointer);
            let q = self.at(o.x, o.y);
            if (q.0 - p.0).hypot(q.1 - p.1) <= self.radius(&o) {
                self.on += 1;
                self.score += dt * 100.0;
            } else {
                self.off += 1;
            }
        }
    }
}

impl App for Aim {
    fn app_id(&self) -> &'static str {
        "leafy-aim"
    }
    fn title(&self) -> String {
        t("Aim trainer").into()
    }
    fn size(&self) -> (u32, u32) {
        (960, 640)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        self.scale = s;
        let c = ui.theme.roles.clone();
        let stats = [
            (t("Score"), format!("{:.0}", self.score)),
            (t("Time"), format!("{:.0} s", self.left.ceil())),
            (t("Accuracy"), format!("{}%", self.accuracy())),
            (t("Reaction"), format!("{:.0} ms", self.reaction())),
        ];
        let pad = 16.0 * s;
        let w = ((area.w - 2.0 * pad - 24.0 * s) / 4.0).min(140.0 * s);
        for (i, (name, value)) in stats.iter().enumerate() {
            let r = Rect::new(area.x + pad + i as f32 * (w + 8.0 * s), area.y + pad, w, 54.0 * s);
            ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(18.0 * s), ui.theme.card());
            ui::label_centered(ui, name, ui::REGULAR, 11.0, Rect::new(r.x, r.y + 5.0 * s, r.w, 18.0 * s), c.on_surface_variant);
            ui::label_centered(ui, value, ui::BOLD, 18.0, Rect::new(r.x, r.y + 22.0 * s, r.w, 26.0 * s), c.on_surface);
        }
        let top = area.y + pad + 66.0 * s;
        self.field = Rect::new(area.x + pad, top, area.w - 2.0 * pad, area.bottom() - pad - top);
        ui::pane(ui.scene, ui.theme, self.field, leafy_render::Corners::uniform(28.0 * s), ui.theme.card());
        if self.phase == Phase::Play {
            for o in &self.targets {
                let (x, y) = self.at(o.x, o.y);
                let grow = 0.6 + 0.4 * (o.born.elapsed().as_secs_f32() / 0.12).min(1.0);
                let r = self.radius(o) * grow;
                for (k, col) in [(1.0, c.primary), (0.76, c.on_primary), (0.5, c.primary), (0.18, c.on_primary)] {
                    ui.scene.push_solid(Rect::new(x - r * k, y - r * k, 2.0 * r * k, 2.0 * r * k), r * k, col);
                }
            }
            return;
        }
        let end = self.phase == Phase::End;
        let (w, h) = ((self.field.w - 24.0 * s).min(600.0 * s), if end { 372.0 } else { 340.0 } * s);
        let card = Rect::new(self.field.x + (self.field.w - w) * 0.5, self.field.y + ((self.field.h - h) * 0.5).max(4.0 * s), w, h);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(28.0 * s), c.container);
        let x = card.x + 24.0 * s;
        ui::label(ui, t(if end { "Time is up" } else { "Aim trainer" }), ui::BOLD, 24.0, x, card.y + 36.0 * s, c.on_surface, card);
        let mut y = card.y + 64.0 * s;
        if end {
            let line = format!("{}: {:.0}   ·   {}: {}%   ·   {}: {:.0}", t("Score"), self.score, t("Accuracy"), self.accuracy(), t("Record"), self.record(self.mode));
            ui::label(ui, &line, ui::REGULAR, 14.0, x, y + 6.0 * s, c.on_surface_variant, card);
            y += 32.0 * s;
        }
        for (i, (_, name, about)) in MODES.iter().enumerate() {
            let r = Rect::new(x, y, w - 48.0 * s, 72.0 * s);
            let hov = ui.hover_mix(&format!("mode{i}"), r);
            let d = ui::scaled(r, 1.0 - (1.0 - ui.press_scale(&format!("mode{i}"), r)).clamp(-0.0, 0.05));
            ui::pane(ui.scene, ui.theme, d, ui::row_corners(i, 3, 24.0 * s, 8.0 * s), ui.theme.control().mix(c.primary_container, hov));
            ui::label(ui, t(name), ui::BOLD, 16.0, r.x + 20.0 * s, r.y + 25.0 * s, c.on_surface, r);
            let star = format!("{:.0}", self.record(i));
            let sw = ui.text.measure(&star, ui::BOLD, 14.0 * s);
            let about = ui::fit(ui, t(about), ui::REGULAR, 12.0, r.w - 80.0 * s - sw);
            ui::label(ui, &about, ui::REGULAR, 12.0, r.x + 20.0 * s, r.y + 48.0 * s, c.on_surface_variant, r);
            ui::label(ui, &star, ui::BOLD, 14.0, r.right() - 18.0 * s - sw, r.y + r.h * 0.5, c.on_surface_variant, r);
            ui::icon(ui, Rect::new(r.right() - 42.0 * s - sw, r.y, 18.0 * s, r.h), glyph::STAR, 14.0, c.on_surface_variant);
            self.hits.add(r, i);
            y += 76.0 * s;
        }
        ui::label(ui, t("Esc: end the round"), ui::REGULAR, 12.0, x, y + 14.0 * s, c.on_surface_variant, card);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        match ev {
            Ev::Move(x, y) => self.pointer = (*x, *y),
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                self.pointer = (*x, *y);
                self.shoot(*x, *y);
            }
            Ev::Up { x, y, .. } if self.phase != Phase::Play => {
                if let Some(m) = self.hits.at(*x, *y) {
                    self.start(m);
                }
            }
            Ev::Key(k) if k.sym == sym::ESCAPE => match self.phase {
                Phase::Menu => cx.close = true,
                _ => self.phase = Phase::Menu,
            },
            _ => {}
        }
        cx.redraw();
    }

    fn animating(&self) -> bool {
        self.phase == Phase::Play
    }
    fn tick(&mut self, dt: f32) {
        if self.phase == Phase::Play {
            self.step(dt.min(0.1));
        }
    }
    fn touch_drags(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bakery_counts_like_glitters() {
        let ups = upgrades();
        let mut b = Bakery::default();
        assert_eq!((b.price(0), b.per_click(&ups)), (15.0, 1.0));
        b.owned[1] = 10;
        assert!((b.per_second(&ups) - 10.0).abs() < 1e-9);
        assert_eq!(b.price(1), (100.0 * 1.15f64.powi(10)).ceil());
        b.bought = vec!["cog1".into()];
        assert!((b.per_second(&ups) - 20.0).abs() < 1e-9);
        assert!(b.open(ups.iter().find(|u| u.id == "cog10").unwrap()));
        assert!(!b.open(ups.iter().find(|u| u.id == "cog1").unwrap()), "bought once");
        let mut ids: Vec<_> = ups.iter().map(|u| &u.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ups.len());
        assert_eq!((short(0.5), short(15.0), short(1250.0), short(2.5e7)), ("0.5".into(), "15".into(), "1.25 K".into(), "25.0 M".into()));
    }

    #[test]
    fn a_round_of_aim_scores_hits_and_misses() {
        let mut a = Aim::new();
        a.start(0);
        assert_eq!(a.targets.len(), 3);
        let (x, y) = a.at(a.targets[0].x, a.targets[0].y);
        a.shoot(x, y);
        assert_eq!((a.on, a.score, a.targets.len()), (1, 100.0, 3));
        a.targets.clear();
        a.shoot(x, y);
        assert_eq!((a.off, a.score, a.accuracy()), (1, 80.0, 50));
        a.step(31.0);
        assert!(a.phase == Phase::End && a.record(0) >= 80.0);
    }
}
