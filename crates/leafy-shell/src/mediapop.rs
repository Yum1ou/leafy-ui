//! The song popup: slides out of the bar's song element with the cover, a
//! wavy progress bar to scrub, the transport buttons and a way into Music.

use crate::iconfont::{self, glyph};
use crate::pop::{place, Pop, PopFx};
use leafy_core::config::IconWeight;
use leafy_core::layout::Rect;
use leafy_core::media::{Media, Repeat};
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::png::Image;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaHit {
    Shuffle,
    Previous,
    PlayPause,
    Next,
    Repeat,
    /// Pressed on the progress bar, 0..1.
    Seek(f32),
    /// The cover, the title or the arrow: the Music window.
    Open,
    Chrome,
    Outside,
}

#[derive(Default)]
pub struct MediaPop {
    pub open: bool,
    pub fx: PopFx,
    pub hover: Option<MediaHit>,
    /// Where a drag on the progress bar is.
    pub scrub: Option<f32>,
    /// The wave settles into a line while paused (0..1).
    wave: f32,
    keys: [KeyFx; 5],
}

/// The buttons, left to right.
const BUTTONS: [MediaHit; 5] = [MediaHit::Shuffle, MediaHit::Previous, MediaHit::PlayPause, MediaHit::Next, MediaHit::Repeat];

/// The motion of one button.
#[derive(Clone, Copy, Default)]
struct KeyFx {
    /// Seconds left of the press, `PRESS` when it has just been pressed.
    left: f32,
    /// On (0..1): its corners tighten.
    on: f32,
    lit: f32,
}

const PRESS: f32 = 0.5;

impl KeyFx {
    /// How far it is pushed: at once in, then back with a small bounce.
    fn push(self) -> f32 {
        push(self.left)
    }
}

fn push(left: f32) -> f32 {
    if left <= 0.0 {
        return 0.0;
    }
    let t = PRESS - left;
    if t < 0.07 {
        return crate::pop::out_cubic(t / 0.07);
    }
    let t = t - 0.07;
    (-t * 11.0).exp() * (t * 13.0).cos()
}

/// The same for the three buttons of the music widget and of the tile in the
/// control centre: previous, play, next.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Press([f32; 3]);

impl Press {
    pub fn hit(&mut self, i: usize) {
        self.0[i] = PRESS;
    }
    pub fn tick(&mut self, dt: f32, animate: bool) -> bool {
        let moving = self.moving();
        self.0 = if animate { self.0.map(|l| (l - dt).max(0.0)) } else { [0.0; 3] };
        moving
    }
    pub fn moving(&self) -> bool {
        self.0 != [0.0; 3]
    }
    /// For telling one look from another.
    pub fn look(&self) -> [u32; 3] {
        self.0.map(f32::to_bits)
    }
    /// How far each is pushed.
    pub fn push(&self) -> [f32; 3] {
        self.0.map(push)
    }
    /// The pressed one widens into its neighbours (an empty one is not there).
    pub fn spread(&self, b: [Rect; 3]) -> [Rect; 3] {
        let p = self.push();
        let give = |i: usize| p[i] * b[i].w.min(b[i].h * 1.5) * 0.1;
        std::array::from_fn(|i| {
            if b[i].is_empty() {
                return b[i];
            }
            let side = |j: Option<usize>| give(i) - j.filter(|j| *j < 3 && !b[*j].is_empty()).map_or(0.0, give);
            let (l, r) = (side(i.checked_sub(1)), side(Some(i + 1)));
            Rect::new(b[i].x - l, b[i].y, b[i].w + l + r, b[i].h)
        })
    }
    /// The arrows jump the way they point.
    pub fn way(&self, i: usize, h: f32) -> f32 {
        self.push()[i] * h * 0.12 * (i as f32 - 1.0)
    }
}

impl MediaPop {
    pub fn visible(&self) -> bool {
        self.open || self.fx.frame(self.open).alpha > 0.004
    }

    pub fn close(&mut self) {
        self.open = false;
        self.scrub = None;
        self.hover = None;
    }

    pub fn tick(&mut self, dt: f32, media: &Media, animate: bool) -> bool {
        if self.open && media.is_empty() {
            // The player went away.
            self.close();
        }
        self.fx.sync(self.open, animate);
        let moving = self.fx.advance(dt);
        if !self.visible() {
            return moving;
        }
        let target = if media.playing { 1.0 } else { 0.0 };
        self.wave += (target - self.wave) * (1.0 - (-dt * 9.0).exp());
        if (self.wave - target).abs() < 0.002 || !animate {
            self.wave = target;
        }
        let on = [media.shuffle, false, media.playing, false, media.repeat != Repeat::Off];
        let mut busy = false;
        for (i, k) in self.keys.iter_mut().enumerate() {
            k.left = if animate { (k.left - dt).max(0.0) } else { 0.0 };
            for (v, to) in [(&mut k.on, on[i]), (&mut k.lit, self.hover == Some(BUTTONS[i]))] {
                let to = to as u8 as f32;
                *v += (to - *v) * (1.0 - (-dt * 16.0).exp());
                if (*v - to).abs() < 0.01 || !animate {
                    *v = to;
                }
                busy |= *v != to;
            }
            busy |= k.left > 0.0;
        }
        moving || busy || self.wave != target
    }

    /// The button for `hit` was pressed.
    pub fn pressed(&mut self, hit: MediaHit) {
        if let Some(i) = BUTTONS.iter().position(|b| *b == hit) {
            self.keys[i].left = PRESS;
        }
    }

    pub fn is_moving(&self) -> bool {
        self.fx.is_moving() || self.scrub.is_some() || self.keys.iter().any(|k| k.left > 0.0)
    }
}

pub struct Layout {
    pub panel: Rect,
    pub cover: Rect,
    pub open: Rect,
    pub progress: Rect,
    /// Shuffle, previous, play, next, repeat.
    pub buttons: [Rect; 5],
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let s = scale;
    let w = (380.0 * s).min(screen.w * 0.94);
    let pad = 16.0 * s;
    let side = 88.0 * s;
    let h = pad + side + 14.0 * s + 22.0 * s + 20.0 * s + 10.0 * s + 48.0 * s + pad;
    let panel = place(Pop::Media, Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + 52.0 * s, w, h), screen, s);
    let cover = Rect::new(panel.x + pad, panel.y + pad, side, side);
    let open = Rect::new(panel.right() - pad - 36.0 * s, panel.y + pad, 36.0 * s, 36.0 * s);
    let progress = Rect::new(panel.x + pad, cover.bottom() + 14.0 * s, w - pad * 2.0, 22.0 * s);
    // Glitter's transport: equal buttons, the play one wider.
    let (bw, play, bh, gap) = (52.0 * s, 84.0 * s, 48.0 * s, 6.0 * s);
    let mut x = panel.x + (w - (bw * 4.0 + play + gap * 4.0)) * 0.5;
    let y = panel.bottom() - pad - bh;
    let buttons = std::array::from_fn(|i| {
        let bw = if i == 2 { play } else { bw };
        let r = Rect::new(x, y, bw, bh);
        x += bw + gap;
        r
    });
    Layout { panel, cover, open, progress, buttons }
}

fn seek_at(progress: Rect, x: f32) -> f32 {
    ((x - progress.x) / progress.w.max(1.0)).clamp(0.0, 1.0)
}

pub fn hit(l: &Layout, x: f32, y: f32) -> MediaHit {
    if !l.panel.contains(x, y) {
        return MediaHit::Outside;
    }
    if let Some(i) = l.buttons.iter().position(|b| b.contains(x, y)) {
        return BUTTONS[i];
    }
    if l.progress.contains(x, y) {
        return MediaHit::Seek(seek_at(l.progress, x));
    }
    if y < l.cover.bottom() {
        return MediaHit::Open;
    }
    MediaHit::Chrome
}

/// Where on the song a drag at `x` is.
pub fn scrub_at(screen: Rect, scale: f32, x: f32) -> f32 {
    seek_at(layout_for(screen, scale).progress, x)
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    pop: &MediaPop,
    media: &Media,
    cover: Option<Arc<Image>>,
    sound: Option<&crate::dac::Probe>,
    screen: Rect,
    time: f32,
    wavy: bool,
    weight: IconWeight,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !pop.visible() {
        return;
    }
    let (s, r) = (scale, &theme.roles);
    let l = layout_for(screen, scale);
    let corner = 28.0 * s;
    let state = pop.fx.frame(pop.open);
    let start = scene.cmds.len();
    scene.push_shadow_off(l.panel, 8.0 * s, corner, Color::BLACK.with_alpha(0.28), 18.0 * s);
    scene.push_glass(l.panel, corner, crate::panel_glass(theme, r.container, 0.96));

    let round = theme.r(20.0 * s);
    match cover {
        Some(image) => {
            scene.push_image(l.cover, round, image);
        }
        None => {
            crate::pane(scene, theme, l.cover, Corners::uniform(round), r.tertiary_container);
            let d = l.cover.w * 0.42;
            let icon = Rect::new(l.cover.x + (l.cover.w - d) * 0.5, l.cover.y + (l.cover.h - d) * 0.5, d, d);
            iconfont::draw(scene, text, icon, glyph::MUSIC_NOTES, weight, r.on_tertiary_container);
        }
    }

    // Title over artist, beside the cover.
    let tx = l.cover.right() + 14.0 * s;
    let room = l.open.x - 8.0 * s - tx;
    // The format and whether it arrives unchanged, under them.
    // What changes the sound takes words: a row of its own.
    let two = sound.is_some_and(|p| matches!(p.path, crate::music::SoundPath::Changed(_)));
    let (u, high) = if two { (0.78 * s, 41.0 * s) } else { (0.92 * s, 22.0 * s) };
    let tags = Rect::new(tx, l.cover.bottom() - high, l.open.right() - tx, high);
    if let Some(sound) = sound {
        let format = sound.format.split(" · ").filter(|f| !f.ends_with("kb/s")).collect::<Vec<_>>().join(" · ");
        let path = if let crate::music::SoundPath::Exact { .. } = sound.path { crate::music::SoundPath::Exact { direct: false } } else { sound.path.clone() };
        crate::music::quality_tags(&format, &path, tags, theme, text, quads, scene, u);
    }
    let mid = if sound.is_some() { l.cover.y + if two { 20.0 } else { 26.0 } * s } else { l.cover.y + l.cover.h * 0.5 };
    quads.clear();
    let title = crate::widgets::fit_text(text, &media.title, 1, 18.0 * s, room);
    let base = if media.artist.is_empty() { mid + 6.0 * s } else { mid - 4.0 * s };
    text.layout(&title, 1, 18.0 * s, tx, base, r.on_surface, quads);
    if !media.artist.is_empty() {
        let artist = crate::widgets::fit_text(text, &media.artist, 0, 14.0 * s, l.open.right() - tx);
        text.layout(&artist, 0, 14.0 * s, tx, mid + 18.0 * s, r.on_surface_variant, quads);
    }
    scene.push_text(quads, Some(l.panel));

    let lit = |hit: bool, base: Color| if hit { base.mix(r.on_surface, 0.10) } else { base };
    let open_hover = pop.hover == Some(MediaHit::Open);
    crate::pane(scene, theme, l.open, Corners::uniform(l.open.h * 0.5), lit(open_hover, r.secondary_container));
    let d = 18.0 * s;
    iconfont::draw(scene, text, Rect::new(l.open.x + (l.open.w - d) * 0.5, l.open.y + (l.open.h - d) * 0.5, d, d), glyph::CARET_RIGHT, IconWeight::Bold, r.on_secondary_container);

    let at = pop.scrub.unwrap_or(media.progress).clamp(0.0, 1.0);
    crate::music::paint_wave(scene, l.progress, at, time, theme, s, if wavy { pop.wave } else { 0.0 }, pop.scrub.is_some());
    quads.clear();
    if media.length > 0.0 {
        let (now, all) = (clock(at as f64 * media.length), clock(media.length));
        let y = l.progress.bottom() + 14.0 * s;
        text.layout(&now, 0, 12.0 * s, l.progress.x, y, r.on_surface_variant, quads);
        let w = text.measure(&all, 0, 12.0 * s);
        text.layout(&all, 0, 12.0 * s, l.progress.right() - w, y, r.on_surface_variant, quads);
        scene.push_text(quads, Some(l.panel));
    }

    let glyphs = [glyph::SHUFFLE, glyph::SKIP_BACK, if media.playing { glyph::PAUSE } else { glyph::PLAY }, glyph::SKIP_FORWARD, glyph::REPEAT];
    // The one pressed takes room from those beside it (M3 button group).
    let push = pop.keys.map(KeyFx::push);
    let give = |i: usize| push[i] * l.buttons[i].w * 0.09;
    for (i, b) in l.buttons.iter().enumerate() {
        let (left, right) = (if i > 0 { give(i) - give(i - 1) } else { 0.0 }, if i < 4 { give(i) - give(i + 1) } else { 0.0 });
        let b = &Rect::new(b.x - left, b.y, b.w + left + right, b.h);
        let key = pop.keys[i];
        let on = match i {
            0 => media.shuffle,
            2 => media.playing,
            4 => media.repeat != Repeat::Off,
            _ => false,
        };
        let (bg, fg) = match (i, on) {
            (2, _) => (r.primary, r.on_primary),
            _ => (r.secondary_container.mix(r.tertiary_container, key.on), r.on_secondary_container.mix(r.on_tertiary_container, key.on)),
        };
        let radius = b.h * (0.5 - 0.2 * key.on.max(push[i].clamp(0.0, 1.0)));
        crate::pane(scene, theme, *b, Corners::uniform(radius), bg.mix(r.on_surface, 0.10 * key.lit));
        let d = if i == 2 { 24.0 * (1.0 - 0.14 * push[i]) } else { 20.0 } * s;
        // The arrows jump the way they point.
        let way = push[i] * 5.0 * s * match i { 1 => -1.0, 3 => 1.0, _ => 0.0 };
        iconfont::draw(scene, text, Rect::new(b.x + (b.w - d) * 0.5 + way, b.y + (b.h - d) * 0.5, d, d), glyphs[i], IconWeight::Fill, fg);
        if i == 4 && media.repeat == Repeat::One {
            iconfont::repeat_one(scene, text, *b, d, fg);
        }
    }
    PopFx::apply(state, scene, start, (l.panel.x + l.panel.w * 0.5, l.panel.y), -crate::pop::SLIDE * s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pressed_button_springs_and_comes_to_rest() {
        let mut p = MediaPop { open: true, ..Default::default() };
        let media = Media { title: "a".into(), ..Default::default() };
        for _ in 0..120 {
            p.tick(1.0 / 60.0, &media, true);
        }
        assert!(!p.tick(1.0 / 60.0, &media, true));
        p.pressed(MediaHit::Next);
        let far: f32 = (0..6).map(|_| { assert!(p.tick(1.0 / 60.0, &media, true)); p.keys[3].push() }).fold(0.0, f32::max);
        assert!(far > 0.6);
        for _ in 0..40 {
            p.tick(1.0 / 60.0, &media, true);
        }
        assert!(p.keys[3].push() == 0.0 && !p.is_moving());
    }

    #[test]
    fn a_press_moves_room_not_the_ends() {
        let b = [0.0, 50.0, 100.0].map(|x| Rect::new(x, 0.0, 44.0, 40.0));
        let mut p = Press::default();
        assert_eq!(p.spread(b), b);
        p.hit(2);
        p.tick(0.07, true);
        let q = p.spread(b);
        assert!(q[2].w > 48.0 && q[1].w < 44.0 && q[0] == b[0] && q[2].x - q[1].right() > 5.9);
        assert!(p.way(2, 40.0) > 4.0 && p.way(1, 40.0) == 0.0);
        (0..60).for_each(|_| { p.tick(1.0 / 60.0, true); });
        assert!(!p.moving());
    }

    #[test]
    fn every_button_is_inside_and_hit() {
        let screen = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let l = layout_for(screen, 1.0);
        for b in &l.buttons {
            assert!(b.x >= l.panel.x && b.right() <= l.panel.right() && b.y > l.progress.bottom());
        }
        let b = l.buttons[2];
        assert_eq!(hit(&l, b.x + 3.0, b.y + 3.0), MediaHit::PlayPause);
        assert_eq!(hit(&l, l.progress.x + l.progress.w * 0.5, l.progress.y + 2.0), MediaHit::Seek(0.5));
        assert_eq!(hit(&l, 2.0, 2.0), MediaHit::Outside);
    }

    #[test]
    fn it_opens_by_the_bar_it_belongs_to() {
        use crate::pop::{set_anchor, Anchor};
        use leafy_core::layout::Edge;
        let screen = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let bar = Rect::new(0.0, 848.0, 1440.0, 52.0);
        set_anchor(Pop::Media, Some(Anchor { chip: Rect::new(1300.0, 850.0, 90.0, 48.0), bar, edge: Edge::Bottom }));
        let p = layout_for(screen, 1.0).panel;
        assert!(p.bottom() < bar.y && p.right() <= 1440.0 && p.x > 900.0, "{p:?}");
        let side = Rect::new(0.0, 0.0, 52.0, 900.0);
        set_anchor(Pop::Media, Some(Anchor { chip: Rect::new(0.0, 860.0, 52.0, 40.0), bar: side, edge: Edge::Left }));
        let p = layout_for(screen, 1.0).panel;
        assert!(p.x > 52.0 && p.bottom() <= 900.0, "{p:?}");
        set_anchor(Pop::Media, None);
    }
}
