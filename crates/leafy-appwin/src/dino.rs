//! The dinosaur that runs when there is no network, in Leafy's shapes and
//! colours. Lengths are in the game's own units: the ground is at 0, up is
//! negative, the dinosaur is 47 tall.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::games::{load, store};
use crate::kit::Rng;
use crate::ui;
use leafy_core::i18n::t;
use leafy_core::json::J;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;

const GRAVITY: f32 = 2300.0;
const JUMP: f32 = 640.0;
const SPEED: (f32, f32) = (360.0, 800.0);
const HOME: f32 = 48.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    /// Cacti side by side: how many, tall ones?
    Cactus(u8, bool),
    /// A bird and how high it flies.
    Bird(f32),
}

#[derive(Clone, Copy, Debug)]
struct Thing {
    x: f32,
    what: What,
}

impl Thing {
    fn size(&self) -> (f32, f32) {
        match self.what {
            What::Cactus(n, tall) => (n as f32 * if tall { 24.0 } else { 18.0 }, if tall { 46.0 } else { 33.0 }),
            What::Bird(_) => (42.0, 24.0),
        }
    }
    /// What it hits with: a little less than one sees.
    fn body(&self) -> Rect {
        let (w, h) = self.size();
        let y = if let What::Bird(up) = self.what { -up - h } else { -h };
        Rect::new(self.x + 4.0, y + 4.0, w - 8.0, h - 4.0)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Ready,
    Run,
    Over,
}

pub struct Dino {
    phase: Phase,
    /// Height above the ground and speed upwards.
    up: f32,
    rise: f32,
    duck: bool,
    /// The jump key is held: a longer jump.
    held: bool,
    speed: f32,
    way: f32,
    things: Vec<Thing>,
    /// Way to run before the next obstacle.
    gap: f32,
    best: u32,
    /// Since the last crash: a key pressed too late must not start again.
    over: f32,
    width: f32,
    rng: Rng,
}

impl Dino {
    pub fn new() -> Dino {
        let best = load("dino.json").and_then(|j| j.get("best")?.num()).unwrap_or(0.0) as u32;
        Dino { phase: Phase::Ready, up: 0.0, rise: 0.0, duck: false, held: false, speed: SPEED.0, way: 0.0, things: Vec::new(), gap: 500.0, best, over: 0.0, width: 720.0, rng: Rng::new() }
    }

    fn score(&self) -> u32 {
        (self.way * 0.025) as u32
    }

    fn start(&mut self) {
        *self = Dino { phase: Phase::Run, best: self.best, width: self.width, ..Dino { phase: Phase::Ready, up: 0.0, rise: 0.0, duck: false, held: false, speed: SPEED.0, way: 0.0, things: Vec::new(), gap: 500.0, best: 0, over: 0.0, width: 0.0, rng: Rng::new() } };
    }

    fn jump(&mut self) {
        match self.phase {
            Phase::Ready => {
                self.start();
                self.jump();
            }
            Phase::Run if self.up <= 0.0 => {
                self.rise = JUMP + (self.speed - SPEED.0) * 0.12;
                self.up = 0.01;
                self.held = true;
            }
            Phase::Over if self.over > 0.5 => self.start(),
            _ => {}
        }
    }

    fn body(&self) -> Rect {
        if self.duck && self.up <= 0.0 { Rect::new(HOME + 6.0, -26.0, 46.0, 24.0) } else { Rect::new(HOME + 10.0, -self.up - 42.0, 26.0, 40.0) }
    }

    fn step(&mut self, dt: f32) {
        self.way += self.speed * dt;
        self.speed = (self.speed + 5.0 * dt).min(SPEED.1);
        if self.up > 0.0 {
            // Down falls faster; a key let go early makes a short jump.
            let pull = if self.duck { 3.0 } else if !self.held && self.rise > 0.0 { 2.0 } else { 1.0 };
            self.up += self.rise * dt;
            self.rise -= GRAVITY * pull * dt;
            if self.up <= 0.0 {
                (self.up, self.rise) = (0.0, 0.0);
            }
        }
        let way = self.speed * dt;
        for o in &mut self.things {
            o.x -= way * if matches!(o.what, What::Bird(_)) { 1.08 } else { 1.0 };
        }
        self.things.retain(|o| o.x > -120.0);
        self.gap -= way;
        if self.gap <= 0.0 {
            let what = if self.score() > 250 && self.rng.next() < 0.25 {
                What::Bird([4.0, 30.0, 58.0][(self.rng.next() * 2.99) as usize])
            } else {
                let tall = self.rng.next() < 0.4;
                let most = if self.speed < 450.0 { 2.0 } else { 3.0 };
                What::Cactus(1 + (self.rng.next() * (most - 0.01)) as u8, tall)
            };
            self.things.push(Thing { x: self.width + 40.0, what });
            // A jump lasts about 0.6 s: always room to land and jump again.
            self.gap = self.speed * (0.95 + self.rng.next() * 0.9);
        }
        let me = self.body();
        let hit = |o: &Thing| {
            let r = o.body();
            r.x < me.right() && r.right() > me.x && r.y < me.bottom() && r.bottom() > me.y
        };
        if self.things.iter().any(hit) {
            self.phase = Phase::Over;
            self.over = 0.0;
            if self.score() > self.best {
                self.best = self.score();
                store("dino.json", &J::obj_from([("best", J::Num(self.best as f64))]));
            }
        }
    }
}

/// Paints in the game's units.
struct Brush {
    x: f32,
    ground: f32,
    k: f32,
    clip: Rect,
}

impl Brush {
    fn block(&self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, r: f32, col: Color) {
        let a = Rect::new(self.x + x * self.k, self.ground + y * self.k, w * self.k, h * self.k);
        let (from, to) = (a.x.max(self.clip.x), a.right().min(self.clip.right()));
        if to > from {
            ui.scene.push_solid(Rect::new(from, a.y, to - from, a.h), (r * self.k).min((to - from) * 0.5), col);
        }
    }
}

impl App for Dino {
    fn app_id(&self) -> &'static str {
        "leafy-dino"
    }
    fn title(&self) -> String {
        t("Dino").into()
    }
    fn size(&self) -> (u32, u32) {
        (900, 460)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let field = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);
        ui::pane(ui.scene, ui.theme, field, Corners::uniform(28.0 * s), ui.theme.card());
        let k = (field.w / 720.0).clamp(0.8 * s, (field.h / 250.0).max(0.8 * s));
        self.width = field.w / k;
        let ground = field.y + field.h * 0.5 + 78.0 * k;
        let b = Brush { x: field.x, ground, k, clip: Rect::new(field.x + 2.0 * s, field.y, field.w - 4.0 * s, field.h) };
        let wide = self.width;
        // Hills and clouds, each at its own pace.
        let soft = c.primary.with_alpha(0.1);
        for i in 0..5 {
            let span = wide + 260.0;
            let x = (i as f32 * span / 5.0 - self.way * 0.12).rem_euclid(span) - 200.0;
            let h = 34.0 + (i * 37 % 40) as f32;
            // (A little wider than the last one starts: a row of them.)
            let r = Rect::new(b.x + x * k, ground - h * k, 210.0 * k, h * k);
            let (from, to) = (r.x.max(b.clip.x), r.right().min(b.clip.right()));
            if to > from {
                let round = |on: bool| if on { 34.0 * k } else { 0.0 };
                let corners = Corners { tl: round(from == r.x), tr: round(to == r.right()), br: 0.0, bl: 0.0 };
                ui.scene.push_solid_corners(Rect::new(from, r.y, to - from, r.h), corners, soft);
            }
        }
        for i in 0..4 {
            let span = wide + 160.0;
            let x = (i as f32 * span / 4.0 + (i * 61 % 90) as f32 - self.way * 0.05).rem_euclid(span) - 100.0;
            let y = -178.0 + (i * 43 % 50) as f32;
            b.block(ui, x, y, 62.0, 15.0, 7.5, c.on_surface.with_alpha(0.1));
            b.block(ui, x + 14.0, y - 9.0, 30.0, 18.0, 9.0, c.on_surface.with_alpha(0.1));
        }
        b.block(ui, 0.0, 0.0, wide, 3.0, 1.5, c.outline);
        for i in 0..22 {
            let span = wide + 60.0;
            let x = (i as f32 * span / 22.0 + (i * 29 % 31) as f32 - self.way).rem_euclid(span) - 30.0;
            b.block(ui, x, 9.0 + (i * 7 % 17) as f32, 4.0 + (i * 5 % 11) as f32, 2.5, 1.2, c.outline.with_alpha(0.6));
        }
        let flap = (self.way / 70.0) as i64 % 2 == 0;
        for o in &self.things {
            let (w, h) = o.size();
            match o.what {
                What::Cactus(n, tall) => {
                    let one = w / n as f32;
                    for i in 0..n {
                        let x = o.x + i as f32 * one;
                        let trunk = one * 0.36;
                        let mid = x + (one - trunk) * 0.5;
                        let top = h - if i % 2 == 1 { 5.0 } else { 0.0 };
                        b.block(ui, mid, -top, trunk, top + 1.0, trunk * 0.5, c.tertiary);
                        let arm = one * 0.2;
                        for (ax, high) in [(x, 0.72), (x + one - arm, 0.86)] {
                            b.block(ui, ax, -top * high, arm, top * 0.4, arm * 0.5, c.tertiary);
                            b.block(ui, ax.min(mid), -top * (high - 0.4) - arm, one * 0.5, arm, arm * 0.5, c.tertiary);
                        }
                        if tall {
                            b.block(ui, mid + trunk * 0.5 - 3.0, -top - 4.0, 6.0, 6.0, 3.0, c.secondary);
                        }
                    }
                }
                What::Bird(up) => {
                    let y = -up - h;
                    b.block(ui, o.x + 8.0, y + 9.0, 28.0, 9.0, 4.5, c.secondary);
                    b.block(ui, o.x, y + 7.0, 14.0, 8.0, 4.0, c.secondary);
                    let wing = if flap { y - 6.0 } else { y + 12.0 };
                    b.block(ui, o.x + 17.0, wing, 10.0, 17.0, 5.0, c.secondary.mix(c.surface, 0.25));
                    b.block(ui, o.x + 5.0, y + 9.0, 2.6, 2.6, 1.3, c.surface);
                }
            }
        }
        // The dinosaur, a leaf on its head.
        let (body, y) = (c.primary, -self.up);
        let run = self.phase == Phase::Run && self.up <= 0.0;
        let left = (self.way / 34.0) as i64 % 2 == 0;
        let legs = if run { if left { (12.0, 5.0) } else { (5.0, 12.0) } } else { (12.0, 12.0) };
        let x = HOME;
        b.block(ui, x + 12.0, y - 13.0, 7.0, legs.0 + 1.0, 3.0, body);
        b.block(ui, x + 24.0, y - 13.0, 7.0, legs.1 + 1.0, 3.0, body);
        let leaf = if self.duck && self.up <= 0.0 {
            b.block(ui, x, y - 24.0, 18.0, 9.0, 4.5, body);
            b.block(ui, x + 8.0, y - 25.0, 34.0, 17.0, 8.0, body);
            b.block(ui, x + 34.0, y - 27.0, 26.0, 16.0, 6.0, body);
            b.block(ui, x + 47.0, y - 23.0, 4.0, 4.0, 2.0, c.on_primary);
            (x + 36.0, y - 38.0)
        } else {
            b.block(ui, x - 2.0, y - 31.0, 9.0, 15.0, 4.5, body);
            b.block(ui, x, y - 24.0, 18.0, 11.0, 5.5, body);
            b.block(ui, x + 6.0, y - 29.0, 28.0, 21.0, 9.0, body);
            b.block(ui, x + 18.0, y - 44.0, 15.0, 30.0, 6.0, body);
            b.block(ui, x + 18.0, y - 47.0, 27.0, 17.0, 6.0, body);
            b.block(ui, x + 31.0, y - 25.0, 9.0, 4.5, 2.2, body);
            let eye = if self.phase == Phase::Over { 6.0 } else { 4.0 };
            b.block(ui, x + 28.0 - (eye - 4.0) * 0.5, y - 42.0 - (eye - 4.0) * 0.5, eye, eye, eye * 0.5, c.on_primary);
            (x + 18.0, y - 60.0)
        };
        let r = Rect::new(b.x + leaf.0 * k, b.ground + leaf.1 * k, 16.0 * k, 16.0 * k);
        ui::icon(ui, r, leafy_shell::iconfont::glyph::LEAF, 15.0 * k / s, c.tertiary);

        let text = if self.best > 0 { format!("{}  {:05}    {:05}", t("High score"), self.best, self.score()) } else { format!("{:05}", self.score()) };
        let w = crate::kit::text_width(ui, &text, ui::BOLD, 15.0);
        ui::label(ui, &text, ui::BOLD, 15.0, field.right() - w - 22.0 * s, field.y + 26.0 * s, c.on_surface_variant, field);
        if self.phase != Phase::Run {
            let over = self.phase == Phase::Over;
            let mid = Rect::new(field.x, field.y + field.h * 0.16, field.w, 34.0 * s);
            ui::label_centered(ui, t(if over { "Game over" } else { "Dino" }), ui::BOLD, 24.0, mid, c.on_surface);
            let hint = if over { "Space or a tap: once more" } else { "Space or a tap: jump. Down: duck." };
            ui::label_centered(ui, t(hint), ui::REGULAR, 14.0, Rect::new(field.x, mid.bottom(), field.w, 24.0 * s), c.on_surface_variant);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        match ev {
            Ev::Key(k) => match k.sym {
                sym::ESCAPE => cx.close = true,
                sym::DOWN | 0x73 | 0x53 => self.duck = true,
                sym::UP | 0x20 | 0x77 | 0x57 | sym::RETURN if !k.repeat => self.jump(),
                _ => {}
            },
            // The lower left corner ducks, for fingers.
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if self.phase == Phase::Run && *y > area.y + area.h * 0.72 && *x < area.x + area.w * 0.5 {
                    self.duck = true;
                } else {
                    self.jump();
                }
            }
            Ev::Up { .. } => (self.duck, self.held) = (false, false),
            _ => return,
        }
        cx.redraw();
    }

    fn key_up(&mut self, sym: u32) {
        match sym {
            sym::DOWN | 0x73 | 0x53 => self.duck = false,
            _ => self.held = false,
        }
    }

    fn animating(&self) -> bool {
        self.phase == Phase::Run || (self.phase == Phase::Over && self.over <= 0.5)
    }
    fn tick(&mut self, dt: f32) {
        self.over += dt;
        // Small steps: nothing is jumped through on a slow frame.
        let mut left = dt.min(0.1);
        while left > 0.0 && self.phase == Phase::Run {
            let d = left.min(1.0 / 120.0);
            self.step(d);
            left -= d;
        }
    }
    fn touch_drags(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Jumps when something is near, ducks under nothing.
    fn play(d: &mut Dino, seconds: f32) {
        for _ in 0..(seconds * 120.0) as u32 {
            let next = d.things.iter().filter(|o| o.x > HOME - 10.0).map(|o| (o.x, o.what)).reduce(|a, b| if a.0 < b.0 { a } else { b });
            if let Some((x, what)) = next {
                let near = (x - HOME) / d.speed < 0.18;
                d.duck = matches!(what, What::Bird(up) if up > 4.0) && (x - HOME) / d.speed < 0.3;
                if near && !d.duck {
                    d.jump();
                }
            }
            d.tick(1.0 / 120.0);
        }
    }

    #[test]
    fn it_can_be_won_and_lost() {
        let mut d = Dino::new();
        d.start();
        play(&mut d, 25.0);
        assert_eq!(d.phase, Phase::Run, "score {}", d.score());
        let mut d = Dino::new();
        d.start();
        for _ in 0..600 {
            d.tick(1.0 / 60.0);
        }
        assert_eq!(d.phase, Phase::Over);
        d.jump();
        assert_eq!(d.phase, Phase::Run);
    }

    #[test]
    fn a_short_press_jumps_lower() {
        let top = |hold: bool| {
            let mut d = Dino::new();
            d.start();
            d.jump();
            let mut top = 0.0f32;
            for i in 0..60 {
                if i == 4 && !hold {
                    d.key_up(0x20);
                }
                d.step(1.0 / 120.0);
                top = top.max(d.up);
            }
            top
        };
        assert!(top(true) > 80.0 && top(false) < top(true) * 0.75);
    }
}
