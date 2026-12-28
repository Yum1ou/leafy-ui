//! Home screen widgets (tablet mode): clock, date, player, battery and a
//! search bar, in Material 3 Expressive: tonal cards, big bold type, pills
//! and the scalloped "cookie" shape. Each takes a resizable block of home
//! grid cells and draws itself for whatever rectangle it gets (it reshapes
//! as it is resized, and the picker shows the same drawing as a preview).

use leafy_core::{theme::Theme, Color};
use leafy_render::{
    scene::{Corners, Scene},
    text::{TextEngine, TextQuad},
    Rect,
};

use crate::{
    fonts, iconfont,
    toys::{self, Toy},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Clock,
    Date,
    Media,
    Battery,
    Search,
    Analog,
    Dots,
    Month,
    Year,
    System,
    Spinner,
    Dice,
    Coin,
    Pop,
    /// An element of an addon, by its id.
    Addon(&'static str),
}

impl Kind {
    pub const ALL: [Kind; 14] = [
        Kind::Clock,
        Kind::Date,
        Kind::Media,
        Kind::Battery,
        Kind::Search,
        Kind::Analog,
        Kind::Dots,
        Kind::Month,
        Kind::Year,
        Kind::System,
        Kind::Spinner,
        Kind::Dice,
        Kind::Coin,
        Kind::Pop,
    ];

    /// Ours and those of addons that are on.
    pub fn all() -> Vec<Kind> {
        Kind::ALL.into_iter().chain(crate::addons::widgets().into_iter().map(Kind::Addon)).collect()
    }

    pub fn id(self) -> &'static str {
        match self {
            Kind::Clock => "widget:clock",
            Kind::Date => "widget:date",
            Kind::Media => "widget:media",
            Kind::Battery => "widget:battery",
            Kind::Search => "widget:search",
            Kind::Analog => "widget:analog",
            Kind::Dots => "widget:dots",
            Kind::Month => "widget:month",
            Kind::Year => "widget:year",
            Kind::System => "widget:system",
            Kind::Spinner => "widget:spinner",
            Kind::Dice => "widget:dice",
            Kind::Coin => "widget:coin",
            Kind::Pop => "widget:pop",
            Kind::Addon(id) => id,
        }
    }

    pub fn from_id(s: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find(|k| k.id() == s).or_else(|| leafy_core::addons::known(s).map(Kind::Addon))
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Clock => leafy_core::i18n::t("Clock"),
            Kind::Date => leafy_core::i18n::t("Date"),
            Kind::Media => leafy_core::i18n::t("Player"),
            Kind::Battery => leafy_core::i18n::t("Battery"),
            Kind::Search => leafy_core::i18n::t("Search"),
            Kind::Analog => leafy_core::i18n::t("Analog clock"),
            Kind::Dots => leafy_core::i18n::t("Dot clock"),
            Kind::Month => leafy_core::i18n::t("Month"),
            Kind::Year => leafy_core::i18n::t("Year"),
            Kind::System => leafy_core::i18n::t("Processor and memory"),
            Kind::Spinner => leafy_core::i18n::t("Fidget spinner"),
            Kind::Dice => leafy_core::i18n::t("Dice"),
            Kind::Coin => leafy_core::i18n::t("Coin"),
            Kind::Pop => leafy_core::i18n::t("Bubbles"),
            Kind::Addon(id) => crate::addons::item(id).map_or("", |i| leafy_core::i18n::t(i.label)),
        }
    }

    /// Cells taken when placed (columns, rows).
    pub fn size(self) -> (u8, u8) {
        match self {
            Kind::Clock => (4, 2),
            Kind::Date => (2, 2),
            Kind::Media => (4, 2),
            Kind::Battery => (2, 1),
            Kind::Search => (4, 1),
            Kind::Analog => (2, 2),
            Kind::Dots => (4, 1),
            Kind::Month => (3, 3),
            Kind::Year => (4, 2),
            Kind::System => (2, 2),
            Kind::Spinner => (2, 2),
            Kind::Dice => (2, 2),
            Kind::Coin => (2, 2),
            Kind::Pop => (3, 2),
            Kind::Addon(id) => crate::addons::item(id).filter(|i| i.draws).map_or((2, 1), |i| i.size),
        }
    }

    pub fn glyph(self) -> char {
        use iconfont::glyph as g;
        match self {
            Kind::Clock => g::SUN,
            Kind::Date => g::SQUARES,
            Kind::Media => g::MUSIC_NOTES,
            Kind::Battery => g::LIGHTNING,
            Kind::Search => g::MAGNIFYING_GLASS,
            Kind::Analog => g::SUN,
            Kind::Dots => g::SQUARES,
            Kind::Month => g::CLIPBOARD,
            Kind::Year => g::LEAF,
            Kind::System => g::SLIDERS,
            Kind::Spinner => g::GAME_CONTROLLER,
            Kind::Dice => g::SHUFFLE,
            Kind::Coin => g::TROPHY,
            Kind::Pop => g::SPARKLE,
            Kind::Addon(id) => crate::addons::item(id).and_then(|i| crate::addons::glyph(&i.icon)).unwrap_or(g::SPARKLE),
        }
    }

    /// The smallest it can be resized to.
    pub fn min_size(self) -> (u8, u8) {
        match self {
            Kind::Clock => (2, 1),
            Kind::Date => (1, 1),
            Kind::Media => (2, 1),
            Kind::Battery => (1, 1),
            Kind::Search => (2, 1),
            Kind::Analog => (1, 1),
            Kind::Dots => (1, 1),
            Kind::Month => (2, 2),
            Kind::Year => (2, 1),
            Kind::System => (1, 1),
            Kind::Spinner => (1, 1),
            Kind::Dice => (1, 1),
            Kind::Coin => (1, 1),
            Kind::Pop => (1, 1),
            Kind::Addon(_) => (1, 1),
        }
    }

    /// The largest it can be resized to.
    pub fn max_size(self) -> (u8, u8) {
        match self {
            Kind::Clock => (8, 3),
            Kind::Date => (4, 2),
            Kind::Media => (8, 3),
            Kind::Battery => (4, 2),
            Kind::Search => (8, 1),
            Kind::Analog => (4, 4),
            Kind::Dots => (8, 3),
            Kind::Month => (5, 4),
            Kind::Year => (8, 4),
            Kind::System => (4, 2),
            Kind::Spinner => (5, 5),
            Kind::Dice => (3, 3),
            Kind::Coin => (3, 3),
            Kind::Pop => (6, 4),
            Kind::Addon(_) => (8, 6),
        }
    }
}

/// What is under a widget.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Card {
    #[default]
    Solid,
    Tone(leafy_core::Color),
    Glass(leafy_core::glass::Glass),
    /// Nothing (or the compositor's glass).
    Bare,
}

pub(crate) fn card(scene: &mut Scene, r: Rect, radius: f32, ctx: &Ctx, theme: &Theme) {
    match ctx.card {
        Card::Solid => scene.push_solid(r, radius, theme.roles.container_high.with_alpha(0.94)),
        Card::Tone(c) => scene.push_solid(r, radius, c),
        Card::Glass(g) => scene.push_glass(r, radius, g),
        Card::Bare => {}
    }
}

/// The card of `kind` in `r` and its radius, when it has one.
pub fn card_of(kind: Kind, r: Rect, scale: f32) -> Option<(Rect, f32)> {
    match kind {
        Kind::Date if r.w <= r.h * 1.5 => None,
        // They are shapes of their own.
        Kind::Analog | Kind::Dice | Kind::Coin => None,
        Kind::Addon(id) if crate::addons::item(id).is_some_and(|i| !i.card) => None,
        Kind::Search => {
            let h = r.h.min(64.0 * scale);
            Some((Rect::new(r.x, r.y + (r.h - h) * 0.5, r.w, h), h * 0.5))
        }
        _ => Some((r, card_radius(r, scale))),
    }
}

/// What the widgets show.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub card: Card,
    pub hour: String,
    pub minute: String,
    /// "Wednesday".
    pub weekday: String,
    pub weekday_short: String,
    pub day: u32,
    /// The month in the form that follows a day ("23 grudnia").
    pub month_long: String,
    pub month: String,
    pub battery: Option<f32>,
    pub charging: bool,
    /// Title, artist, playing, progress.
    pub media: Option<(String, String, bool, f32)>,
    pub cover: Option<std::sync::Arc<leafy_render::png::Image>>,
    pub now: crate::datetime::DateTime,
    /// How busy the processor is and how full the memory, 0..1.
    pub system: (f32, f32),
    pub toys: crate::toys::Toys,
    /// The media buttons, just pressed.
    pub press: crate::mediapop::Press,
}

/// Where a tap on a widget lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    None,
    Prev,
    Play,
    Next,
    Search,
    Toy(crate::toys::Toy, usize),
    /// An addon's own command.
    Tap(&'static str),
    /// A point of a widget that an addon draws.
    At(&'static str, i32, i32),
}

/// Corner of a widget card.
pub fn card_radius(r: Rect, scale: f32) -> f32 {
    let m = r.h.min(r.w);
    (20.0 * scale).max(m * 0.12).min(m * 0.5)
}

/// Where the player's parts go in `r`.
#[derive(Clone, Copy, Debug)]
pub struct MediaLayout {
    pub art: Rect,
    /// Title and artist go here.
    pub text: Rect,
    /// The wavy progress bar (none when there is no room for it).
    pub progress: Option<Rect>,
    pub prev: Option<Rect>,
    pub play: Rect,
    pub next: Option<Rect>,
    pub tall: bool,
}

pub fn media_layout(r: Rect, scale: f32) -> MediaLayout {
    let s = scale;
    let tall = r.h >= 150.0 * s;
    if !tall {
        // One row: a pill with a round cover, the title and the buttons.
        let pad = (r.h * 0.14).max(8.0 * s);
        let d = (r.h - pad * 2.0).max(0.0);
        let art = Rect::new(r.x + pad, r.y + pad, d, d);
        let b = (d * 0.86).min(56.0 * s);
        let y = r.y + (r.h - b) * 0.5;
        let play_end = Rect::new(r.right() - pad - b * 1.45, y, b * 1.45, b);
        let (prev, play, next, left) = if play_end.x - art.right() > 260.0 * s {
            // Room for all three: previous, play, next at the right end.
            let next = Rect::new(r.right() - pad - b, y, b, b);
            let play = Rect::new(next.x - 6.0 * s - b * 1.45, y, b * 1.45, b);
            let prev = Rect::new(play.x - 6.0 * s - b, y, b, b);
            (Some(prev), play, Some(next), prev.x)
        } else {
            (None, play_end, None, play_end.x)
        };
        let x0 = art.right() + 12.0 * s;
        let text = Rect::new(x0, r.y, (left - 10.0 * s - x0).max(0.0), r.h);
        return MediaLayout { art, text, progress: None, prev, play, next, tall };
    }
    let pad = 18.0 * s;
    let b = (r.h * 0.30).clamp(40.0 * s, 60.0 * s);
    let y = r.bottom() - pad - b;
    let art_d = (r.h - pad * 2.0).min(r.w * 0.34).max(0.0);
    let art = Rect::new(r.x + pad, r.y + pad, art_d, art_d);
    let x0 = art.right() + 16.0 * s;
    let play_w = b * 1.5;
    let next = Rect::new(r.right() - pad - b, y, b, b);
    let play = Rect::new(next.x - 6.0 * s - play_w, y, play_w, b);
    let prev = Rect::new(play.x - 6.0 * s - b, y, b, b);
    if prev.x - x0 > 60.0 * s {
        let progress = Rect::new(x0, y + b * 0.5 - 12.0 * s, prev.x - 14.0 * s - x0, 24.0 * s);
        let text = Rect::new(x0, art.y, (r.right() - pad - x0).max(0.0), (y - art.y).max(0.0));
        return MediaLayout { art, text, progress: Some(progress), prev: Some(prev), play, next: Some(next), tall };
    }
    // Narrow and tall: buttons along the bottom, cover and text above.
    let b = ((r.w - pad * 2.0) / 4.2).min(b);
    let y = r.bottom() - pad - b;
    let play = Rect::new(r.x + (r.w - b * 1.5) * 0.5, y, b * 1.5, b);
    let prev = Rect::new(play.x - 6.0 * s - b, y, b, b);
    let next = Rect::new(play.right() + 6.0 * s, y, b, b);
    let art_d = (y - pad - r.y - 10.0 * s).min(r.w * 0.42).max(0.0);
    let art = Rect::new(r.x + pad, r.y + pad, art_d, art_d);
    let x0 = art.right() + 12.0 * s;
    let text = Rect::new(x0, art.y, (r.right() - pad - x0).max(0.0), art_d);
    MediaLayout { art, text, progress: None, prev: Some(prev), play, next: Some(next), tall }
}

pub fn hit(kind: Kind, r: Rect, scale: f32, x: f32, y: f32) -> Hit {
    match kind {
        Kind::Media => {
            let m = media_layout(r, scale);
            let grow = |b: Rect| Rect::new(b.x - 3.0 * scale, b.y - 6.0 * scale, b.w + 6.0 * scale, b.h + 12.0 * scale);
            if grow(m.play).contains(x, y) {
                Hit::Play
            } else if m.prev.is_some_and(|b| grow(b).contains(x, y)) {
                Hit::Prev
            } else if m.next.is_some_and(|b| grow(b).contains(x, y)) {
                Hit::Next
            } else {
                Hit::None
            }
        }
        Kind::Search => Hit::Search,
        Kind::Addon(id) => match crate::addons::picture(id) {
            Some((p, _)) => {
                let (x, y) = p.field(r, x, y);
                Hit::At(id, x as i32, y as i32)
            }
            None => Hit::Tap(id),
        },
        Kind::Spinner => Hit::Toy(Toy::Spinner, 0),
        Kind::Dice => Hit::Toy(Toy::Dice, 0),
        Kind::Coin => Hit::Toy(Toy::Coin, 0),
        Kind::Pop => {
            let all = crate::toys::bubbles(r, scale);
            all.iter().position(|b| b.contains(x, y)).map_or(Hit::None, |i| Hit::Toy(Toy::Pop(i as u8), all.len()))
        }
        _ => Hit::None,
    }
}

#[allow(clippy::too_many_arguments)]
fn line(text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: &str, font: u8, px: f32, x: f32, base: f32, color: Color, clip: Option<Rect>) {
    quads.clear();
    text.layout(s, font, px, x, base, color, quads);
    scene.push_text(quads, clip);
}

#[allow(clippy::too_many_arguments)]
fn centred(text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: &str, font: u8, px: f32, cx: f32, base: f32, color: Color, clip: Option<Rect>) {
    let w = text.measure(s, font, px);
    line(text, quads, scene, s, font, px, cx - w * 0.5, base, color, clip);
}

/// The largest size (up to `px`) at which `s` fits in `max_w`.
fn fit_px(text: &TextEngine, s: &str, font: u8, px: f32, max_w: f32) -> f32 {
    let w = text.measure(s, font, px);
    if w > max_w && w > 0.0 {
        px * max_w / w
    } else {
        px
    }
}

/// M3 Expressive's scalloped "cookie" (9 lobes), from discs: a core and a
/// ring of lobes whose union is the soft wavy outline. `color` should be
/// opaque (the discs overlap).
pub fn cookie(scene: &mut Scene, c: Rect, color: Color) {
    let d = c.w.min(c.h);
    let (cx, cy) = (c.x + c.w * 0.5, c.y + c.h * 0.5);
    let r = d * 0.5;
    let core = r * 0.89;
    scene.push_solid(Rect::new(cx - core, cy - core, core * 2.0, core * 2.0), core, color);
    let lobe = r * 0.36;
    let at = r - lobe;
    const N: usize = 9;
    for i in 0..N {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / N as f32;
        let (x, y) = (cx + a.cos() * at, cy + a.sin() * at);
        scene.push_solid(Rect::new(x - lobe, y - lobe, lobe * 2.0, lobe * 2.0), lobe, color);
    }
}

/// Draw `kind` into `r`.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    kind: Kind,
    r: Rect,
    ctx: &Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    weight: leafy_core::config::IconWeight,
) {
    if r.w < 8.0 || r.h < 8.0 {
        return;
    }
    let s = scale;
    let roles = &theme.roles;
    let radius = card_radius(r, s);
    match kind {
        Kind::Clock => {
            // A tonal card with big two-tone digits: hours in the primary
            // tone, minutes in the tertiary one.
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let pad = (r.h.min(r.w) * 0.1).max(10.0 * s);
            let inner = Rect::new(r.x + pad, r.y + pad, r.w - pad * 2.0, r.h - pad * 2.0);
            let stacked = r.h > r.w * 0.85;
            let show_date = (r.h >= 150.0 * s && !stacked) || r.h >= 260.0 * s;
            let date_px = (16.0 * s).min(r.h * 0.11).max(11.0 * s);
            let date_h = if show_date { date_px * 2.2 } else { 0.0 };
            let avail = inner.h - date_h;
            let cx = r.x + r.w * 0.5;
            if stacked {
                let px = fit_px(text, "88", fonts::BOLD, avail * 0.56, inner.w * 0.96);
                let top = inner.y + (avail - px * 1.62) * 0.5;
                centred(text, quads, scene, &ctx.hour, fonts::BOLD, px, cx, top + px * 0.76, roles.primary, Some(r));
                centred(text, quads, scene, &ctx.minute, fonts::BOLD, px, cx, top + px * 1.6, roles.tertiary, Some(r));
            } else {
                let hm = format!("{}:{}", ctx.hour, ctx.minute);
                let px = fit_px(text, &hm, fonts::BOLD, avail * 0.92, inner.w * 0.94);
                let hw = text.measure(&ctx.hour, fonts::BOLD, px);
                let cw = text.measure(":", fonts::BOLD, px);
                let x = cx - text.measure(&hm, fonts::BOLD, px) * 0.5;
                let base = inner.y + (avail + px * 0.72) * 0.5;
                line(text, quads, scene, &ctx.hour, fonts::BOLD, px, x, base, roles.primary, Some(r));
                line(text, quads, scene, ":", fonts::BOLD, px, x + hw, base, roles.on_surface_variant.with_alpha(0.6), Some(r));
                line(text, quads, scene, &ctx.minute, fonts::BOLD, px, x + hw + cw, base, roles.tertiary, Some(r));
            }
            if show_date {
                let date = format!("{}, {} {}", ctx.weekday, ctx.day, ctx.month_long);
                let d = text.fit(&date, fonts::MEDIUM, date_px, inner.w);
                centred(text, quads, scene, &d, fonts::MEDIUM, date_px, cx, inner.bottom() - date_px * 0.35, roles.on_surface_variant, Some(r));
            }
        }
        Kind::Date => {
            let wide = r.w > r.h * 1.5;
            let pad = 8.0 * s;
            let d = if wide { r.h - pad * 2.0 } else { r.w.min(r.h) - pad * 2.0 };
            if wide {
                card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            }
            let c = if wide { Rect::new(r.x + pad, r.y + pad, d, d) } else { Rect::new(r.x + (r.w - d) * 0.5, r.y + (r.h - d) * 0.5, d, d) };
            cookie(scene, c, roles.primary_container);
            let on = roles.on_primary_container;
            let cx = c.x + d * 0.5;
            let day = ctx.day.to_string();
            if d >= 120.0 * s {
                let spx = d * 0.11;
                centred(text, quads, scene, &ctx.weekday_short, fonts::MEDIUM, spx, cx, c.y + d * 0.29, on, None);
                centred(text, quads, scene, &day, fonts::BOLD, d * 0.40, cx, c.y + d * 0.66, on, None);
                centred(text, quads, scene, &ctx.month, fonts::MEDIUM, spx, cx, c.y + d * 0.83, on.with_alpha(0.8), None);
            } else {
                centred(text, quads, scene, &day, fonts::BOLD, d * 0.46, cx, c.y + d * 0.66, on, None);
            }
            if wide {
                let tx = c.right() + 16.0 * s;
                let max_w = r.right() - 18.0 * s - tx;
                let tpx = (r.h * 0.2).min(28.0 * s);
                let wd = text.fit(&ctx.weekday, fonts::BOLD, tpx, max_w);
                line(text, quads, scene, &wd, fonts::BOLD, tpx, tx, r.y + r.h * 0.5 - tpx * 0.1, roles.on_surface, Some(r));
                let spx = tpx * 0.62;
                let md = text.fit(&format!("{} {}", ctx.day, ctx.month_long), fonts::MEDIUM, spx, max_w);
                line(text, quads, scene, &md, fonts::MEDIUM, spx, tx, r.y + r.h * 0.5 + spx * 1.5, roles.on_surface_variant, Some(r));
            }
        }
        Kind::Media => {
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let m = media_layout(r, s);
            let (title, artist, playing, progress) =
                ctx.media.clone().unwrap_or_else(|| (leafy_core::i18n::t("Nothing playing").to_string(), String::new(), false, 0.0));
            // Cover: a rounded tile (a circle in the one-row pill).
            let art_r = if m.tall { m.art.w * 0.3 } else { m.art.w * 0.5 };
            scene.push_solid(m.art, art_r, roles.tertiary_container);
            let g = m.art.w * 0.44;
            match &ctx.cover {
                Some(image) if ctx.media.is_some() => drop(scene.push_image(m.art, art_r, image.clone())),
                _ => {
                    let _ = iconfont::draw(scene, text, Rect::new(m.art.x + (m.art.w - g) * 0.5, m.art.y + (m.art.h - g) * 0.5, g, g), iconfont::glyph::MUSIC_NOTES, weight, roles.on_tertiary_container);
                }
            }
            if m.text.w > 24.0 * s {
                let tpx = if m.tall { (r.h * 0.11).clamp(15.0 * s, 22.0 * s) } else { (r.h * 0.2).clamp(13.0 * s, 17.0 * s) };
                let apx = tpx * 0.8;
                let two = !artist.is_empty();
                let block = if two { tpx + apx * 1.45 } else { tpx };
                let top = if m.tall { m.text.y + tpx * 0.95 } else { m.text.y + (m.text.h - block) * 0.5 + tpx * 0.8 };
                let t = text.fit(&title, fonts::BOLD, tpx, m.text.w);
                line(text, quads, scene, &t, fonts::BOLD, tpx, m.text.x, top, roles.on_surface, Some(r));
                if two {
                    let a = text.fit(&artist, fonts::REGULAR, apx, m.text.w);
                    line(text, quads, scene, &a, fonts::REGULAR, apx, m.text.x, top + apx * 1.45, roles.on_surface_variant, Some(r));
                }
            }
            if let Some(p) = m.progress {
                // Expressive wavy progress while it plays (a still wave: no
                // frames are drawn for it), flat when paused.
                crate::music::paint_wave(scene, p, progress, 0.0, theme, s, if playing { 1.0 } else { 0.0 }, false);
            }
            // Playing = active: radius 0.3 × height; paused: fully round.
            let push = ctx.press.push();
            let [prev, pl, next] = ctx.press.spread([m.prev.unwrap_or_default(), m.play, m.next.unwrap_or_default()]);
            let tight = |i: usize| 0.5 - 0.2 * push[i].clamp(0.0, 1.0);
            crate::pane(scene, theme, pl, leafy_render::Corners::uniform(pl.h * if playing { 0.3 } else { tight(1) }), roles.primary);
            let ico = |scene: &mut Scene, text: &mut TextEngine, i: usize, b: Rect, ch: char, fg: Color| {
                let g = b.h * if i == 1 { 0.5 - 0.07 * push[1] } else { 0.5 };
                iconfont::draw(scene, text, Rect::new(b.x + (b.w - g) * 0.5 + ctx.press.way(i, b.h), b.y + (b.h - g) * 0.5, g, g), ch, weight, fg);
            };
            ico(scene, text, 1, pl, if playing { iconfont::glyph::PAUSE } else { iconfont::glyph::PLAY }, roles.on_primary);
            for (i, b, ch) in [(0, prev, iconfont::glyph::SKIP_BACK), (2, next, iconfont::glyph::SKIP_FORWARD)] {
                if !b.is_empty() {
                    crate::pane(scene, theme, b, leafy_render::Corners::uniform(b.h * tight(i)), roles.secondary_container);
                    ico(scene, text, i, b, ch, roles.on_secondary_container);
                }
            }
        }
        Kind::Battery => {
            let level = ctx.battery.unwrap_or(0.0).clamp(0.0, 1.0);
            let low = level < 0.15 && !ctx.charging;
            let (fill, on_fill) = if low {
                (roles.error, roles.on_error)
            } else if ctx.charging {
                (roles.tertiary, roles.on_tertiary)
            } else {
                (roles.primary, roles.on_primary)
            };
            let pct = format!("{:.0}%", level * 100.0);
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let pad = (r.h.min(r.w) * 0.1).max(8.0 * s);
            let inner = Rect::new(r.x + pad, r.y + pad, r.w - pad * 2.0, r.h - pad * 2.0);
            if r.w < r.h * 1.5 {
                // Square: it fills from the bottom like a glass, the number
                // on top.
                let ir = (radius - pad).max(inner.w.min(inner.h) * 0.2);
                scene.push_solid(inner, ir, roles.secondary_container);
                let fh = (inner.h * level).max(ir);
                let f = Rect::new(inner.x, inner.bottom() - fh, inner.w, fh);
                scene.push_solid(f, ir.min(fh * 0.5), fill);
                let px = fit_px(text, &pct, fonts::BOLD, inner.h * 0.3, inner.w * 0.86);
                let base = inner.y + inner.h * 0.5 + px * 0.36;
                // The colour of what is under the number.
                let fg = if f.y < base - px * 0.4 { on_fill } else { roles.on_secondary_container };
                centred(text, quads, scene, &pct, fonts::BOLD, px, inner.x + inner.w * 0.5, base, fg, None);
                if ctx.charging {
                    let g = px * 0.6;
                    iconfont::draw(scene, text, Rect::new(inner.x + (inner.w - g) * 0.5, base - px - g * 0.9, g, g), iconfont::glyph::LIGHTNING, weight, fg);
                }
            } else {
                // Wide: the big number, then a thick pill that fills.
                let px = (inner.h * 0.6).min(34.0 * s);
                let tw = text.measure(&pct, fonts::BOLD, px);
                line(text, quads, scene, &pct, fonts::BOLD, px, inner.x + 6.0 * s, inner.y + inner.h * 0.5 + px * 0.36, roles.on_surface, Some(r));
                let bx = inner.x + 6.0 * s + tw + 14.0 * s;
                let bh = inner.h.min(36.0 * s);
                let bar = Rect::new(bx, inner.y + (inner.h - bh) * 0.5, (inner.right() - bx).max(0.0), bh);
                if bar.w > bh {
                    scene.push_solid(bar, bh * 0.5, roles.secondary_container);
                    let f = Rect::new(bar.x, bar.y, (bar.w * level).max(bh), bh);
                    scene.push_solid(f, bh * 0.5, fill);
                    if ctx.charging {
                        let g = bh * 0.6;
                        iconfont::draw(scene, text, Rect::new(f.right() - bh * 0.5 - g * 0.5, f.y + (bh - g) * 0.5, g, g), iconfont::glyph::LIGHTNING, weight, on_fill);
                    }
                }
            }
        }
        Kind::Analog => {
            let d = r.w.min(r.h);
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            cookie(scene, Rect::new(cx - d * 0.5, cy - d * 0.5, d, d), roles.primary_container);
            for i in 0..12 {
                let a = i as f32 * std::f32::consts::TAU / 12.0;
                let (far, w) = (d * 0.39, if i % 3 == 0 { d * 0.022 } else { d * 0.011 });
                scene.push_solid(Rect::new(cx + a.cos() * far - w, cy + a.sin() * far - w, w * 2.0, w * 2.0), w, roles.on_primary_container.with_alpha(if i % 3 == 0 { 0.8 } else { 0.4 }));
            }
            let minute = ctx.now.minute as f32 / 60.0;
            let hour = ((ctx.now.hour % 12) as f32 + minute) / 12.0;
            for (turn, long, wide, color) in [(hour, 0.2, 0.075, roles.on_primary_container), (minute, 0.31, 0.055, roles.tertiary)] {
                let a = turn * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                toys::bar(scene, (cx, cy), (cx + a.cos() * d * long, cy + a.sin() * d * long), (d * wide, d * wide), color);
            }
            scene.push_solid(Rect::new(cx - d * 0.02, cy - d * 0.02, d * 0.04, d * 0.04), d * 0.02, roles.primary_container);
        }
        Kind::Month => {
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let lang = leafy_core::i18n::current();
            let pad = (r.h.min(r.w) * 0.07).max(10.0 * s);
            let inner = Rect::new(r.x + pad, r.y + pad, r.w - pad * 2.0, r.h - pad * 2.0);
            let head = (inner.h * 0.13).clamp(12.0 * s, 24.0 * s);
            let title = format!("{} {}", leafy_core::i18n::month(lang, ctx.now.month, false, true), ctx.now.year);
            let title = text.fit(&title, fonts::BOLD, head, inner.w - 8.0 * s);
            line(text, quads, scene, &title, fonts::BOLD, head, inner.x + 4.0 * s, inner.y + head * 0.85, roles.on_surface, Some(r));
            let top = inner.y + head * 1.5;
            let (cw, ch) = (inner.w / 7.0, (inner.bottom() - top) / 7.0);
            let px = (ch * 0.56).min(cw * 0.46);
            // Monday first, as in the calendar of the bar.
            let first = (ctx.now.weekday + 6 + 35 - (ctx.now.day - 1)) % 7;
            for i in 0..7 {
                centred(text, quads, scene, leafy_core::i18n::calendar_heads(lang)[i as usize], fonts::MEDIUM, px * 0.85, inner.x + (i as f32 + 0.5) * cw, top + ch * 0.5 + px * 0.3, roles.on_surface_variant, Some(r));
            }
            for day in 1..=crate::calendar::days_in_month(ctx.now.year, ctx.now.month) {
                let at = first + day - 1;
                let (x, y) = (inner.x + ((at % 7) as f32 + 0.5) * cw, top + ((at / 7) as f32 + 1.5) * ch);
                let today = day == ctx.now.day;
                if today {
                    let d = cw.min(ch) * 0.96;
                    scene.push_solid(Rect::new(x - d * 0.5, y - d * 0.5, d, d), d * 0.3, roles.primary);
                }
                let color = if today { roles.on_primary } else if at % 7 > 4 { roles.tertiary } else { roles.on_surface };
                centred(text, quads, scene, &day.to_string(), if today { fonts::BOLD } else { fonts::MEDIUM }, px, x, y + px * 0.36, color, Some(r));
            }
        }
        Kind::System => {
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let pad = (r.h.min(r.w) * 0.09).max(8.0 * s);
            let gap = 6.0 * s;
            let wide = r.w > r.h * 1.5;
            let (w, h) = if wide { ((r.w - pad * 2.0 - gap) * 0.5, r.h - pad * 2.0) } else { (r.w - pad * 2.0, (r.h - pad * 2.0 - gap) * 0.5) };
            for (i, (name, part, fill, on)) in [("CPU", ctx.system.0, roles.primary, roles.on_primary), ("RAM", ctx.system.1, roles.tertiary, roles.on_tertiary)].into_iter().enumerate() {
                let n = i as f32;
                let b = if wide { Rect::new(r.x + pad + n * (w + gap), r.y + pad, w, h) } else { Rect::new(r.x + pad, r.y + pad + n * (h + gap), w, h) };
                let round = h.min(w) * 0.3;
                scene.push_solid(b, round, roles.secondary_container);
                let full = Rect::new(b.x, b.y, (w * part.clamp(0.0, 1.0)).max(round * 2.0), h);
                scene.push_solid(full, round, fill);
                let px = (h * 0.34).min(w * 0.17).min(26.0 * s);
                let base = b.y + h * 0.5 + px * 0.36;
                let said = format!("{:.0}%", part * 100.0);
                // Each word in the colour of what is under it.
                for (word, font, x) in [(name, fonts::MEDIUM, b.x + px * 0.8), (said.as_str(), fonts::BOLD, b.right() - px * 0.8 - text.measure(&said, fonts::BOLD, px))] {
                    let mid = x + text.measure(word, font, px) * 0.5;
                    line(text, quads, scene, word, font, px, x, base, if mid < full.right() { on } else { roles.on_secondary_container }, Some(b));
                }
            }
        }
        Kind::Dots | Kind::Year | Kind::Spinner | Kind::Pop => {
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            match kind {
                Kind::Dots => toys::dot_clock(scene, r, ctx, theme),
                Kind::Spinner => toys::spinner(scene, r, &ctx.toys, theme, text, quads, s),
                Kind::Pop => toys::pop(scene, r, &ctx.toys, theme, s),
                _ => {
                    let day = |m, d| crate::datetime::days_from_civil(ctx.now.year, m, d);
                    let start = day(1, 1);
                    toys::year(scene, r, (day(ctx.now.month, ctx.now.day) - start + 1) as u32, (day(12, 31) - start + 1) as u32, ctx.now.year, theme, text, quads, s);
                }
            }
        }
        Kind::Dice => toys::dice(scene, r, &ctx.toys, theme),
        Kind::Coin => toys::coin(scene, r, &ctx.toys, theme, text, quads),
        Kind::Addon(id) => {
            let Some(it) = crate::addons::item(id) else { return };
            if let Some((p, _)) = crate::addons::picture(id).filter(|p| !p.0.is_empty()) {
                if it.card {
                    card(scene, r, radius, ctx, theme);
                    crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
                }
                p.paint(r, theme, text, quads, scene, weight);
                return;
            }
            card(scene, r, radius, ctx, theme);
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(radius), 1.0);
            let pad = (r.h.min(r.w) * 0.16).max(12.0 * s);
            let inner = Rect::new(r.x + pad, r.y + pad, r.w - pad * 2.0, r.h - pad * 2.0);
            let small = (inner.h * 0.24).clamp(10.0 * s, 16.0 * s);
            let mut x = inner.x;
            if let Some(g) = crate::addons::glyph(&it.icon) {
                let d = small * 1.35;
                iconfont::draw(scene, text, Rect::new(x, inner.y, d, d), g, weight, roles.primary);
                x += d + 6.0 * s;
            }
            let label = text.fit(leafy_core::i18n::t(it.label), fonts::MEDIUM, small, inner.right() - x);
            line(text, quads, scene, &label, fonts::MEDIUM, small, x, inner.y + small * 1.05, roles.on_surface_variant, Some(r));
            let said = crate::addons::text(id);
            let said = if said.is_empty() { "–".to_string() } else { said };
            let px = fit_px(text, &said, fonts::BOLD, (inner.h - small * 1.6) * 0.95, inner.w);
            line(text, quads, scene, &said, fonts::BOLD, px, inner.x, inner.bottom() - px * 0.12, roles.primary, Some(r));
        }
        Kind::Search => {
            let h = r.h.min(64.0 * s);
            let pill = Rect::new(r.x, r.y + (r.h - h) * 0.5, r.w, h);
            card(scene, pill, h * 0.5, ctx, theme);
            // The leading icon in a tonal circle.
            let d = h - 14.0 * s;
            let lead = Rect::new(pill.x + 7.0 * s, pill.y + 7.0 * s, d, d);
            scene.push_solid(lead, d * 0.5, roles.primary_container);
            let g = d * 0.5;
            iconfont::draw(scene, text, Rect::new(lead.x + (d - g) * 0.5, lead.y + (d - g) * 0.5, g, g), iconfont::glyph::MAGNIFYING_GLASS, weight, roles.on_primary_container);
            let px = (h * 0.28).min(17.0 * s);
            let tx = lead.right() + 14.0 * s;
            let label = text.fit(leafy_core::i18n::t("Search apps"), fonts::MEDIUM, px, pill.right() - 20.0 * s - tx);
            line(text, quads, scene, &label, fonts::MEDIUM, px, tx, pill.y + h * 0.5 + px * 0.36, roles.on_surface_variant, Some(pill));
        }
    }
}

/// The resize frame over a widget in edit mode: an outline and a handle
/// at each edge's middle (`handles` are their touch areas).
pub fn paint_frame(scene: &mut Scene, r: Rect, theme: &Theme, scale: f32, handles: &[Rect]) {
    let w = 2.5 * scale;
    let rad = card_radius(r, scale) + 4.0 * scale;
    let outer = Rect::new(r.x - 4.0 * scale, r.y - 4.0 * scale, r.w + 8.0 * scale, r.h + 8.0 * scale);
    let hole = Rect::new(outer.x + w, outer.y + w, outer.w - w * 2.0, outer.h - w * 2.0);
    scene.push_ring_corners(outer, Corners::uniform(rad), hole, Corners::uniform((rad - w).max(0.0)), theme.roles.primary);
    for h in handles {
        let d = 18.0 * scale;
        let c = Rect::new(h.x + (h.w - d) * 0.5, h.y + (h.h - d) * 0.5, d, d);
        scene.push_solid(c, d * 0.5, theme.roles.on_primary);
        let i = Rect::new(c.x + 3.0 * scale, c.y + 3.0 * scale, d - 6.0 * scale, d - 6.0 * scale);
        scene.push_solid(i, i.w * 0.5, theme.roles.primary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_sizes_are_in_range_and_the_player_buttons_take_taps() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_id(k.id()), Some(k));
            let ((w, h), (a, b), (c, d)) = (k.size(), k.min_size(), k.max_size());
            assert!(a <= w && w <= c && b <= h && h <= d, "{k:?}");
        }
        for r in [Rect::new(0.0, 0.0, 440.0, 220.0), Rect::new(0.0, 0.0, 440.0, 100.0), Rect::new(0.0, 0.0, 700.0, 100.0), Rect::new(0.0, 0.0, 220.0, 220.0)] {
            let m = media_layout(r, 1.0);
            let pl = m.play;
            assert!(pl.x >= r.x && pl.right() <= r.right() && pl.bottom() <= r.bottom(), "{r:?} {m:?}");
            assert_eq!(hit(Kind::Media, r, 1.0, pl.x + pl.w * 0.5, pl.y + pl.h * 0.5), Hit::Play, "{r:?}");
            if let Some(n) = m.next {
                assert!(n.x >= r.x && n.right() <= r.right(), "{r:?} {m:?}");
                assert_eq!(hit(Kind::Media, r, 1.0, n.x + n.w * 0.5, n.y + n.h * 0.5), Hit::Next, "{r:?}");
            }
            assert_eq!(hit(Kind::Media, r, 1.0, m.art.x + 2.0, m.art.y + 2.0), Hit::None);
        }
    }
}
