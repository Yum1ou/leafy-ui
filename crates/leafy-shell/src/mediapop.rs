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
        moving || self.wave != target
    }

    pub fn is_moving(&self) -> bool {
        self.fx.is_moving() || self.scrub.is_some()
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
    const BUTTONS: [MediaHit; 5] = [MediaHit::Shuffle, MediaHit::Previous, MediaHit::PlayPause, MediaHit::Next, MediaHit::Repeat];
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
            crate::pane(scene, theme, l.cover, Corners::uniform(round), theme.control());
            let d = l.cover.w * 0.42;
            let icon = Rect::new(l.cover.x + (l.cover.w - d) * 0.5, l.cover.y + (l.cover.h - d) * 0.5, d, d);
            iconfont::draw(scene, text, icon, glyph::MUSIC_NOTES, weight, r.primary);
        }
    }

    // Title over artist, beside the cover.
    let tx = l.cover.right() + 14.0 * s;
    let room = l.open.x - 8.0 * s - tx;
    let mid = l.cover.y + l.cover.h * 0.5;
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
    crate::pane(scene, theme, l.open, Corners::uniform(l.open.h * 0.5), lit(open_hover, theme.control()));
    let d = 18.0 * s;
    iconfont::draw(scene, text, Rect::new(l.open.x + (l.open.w - d) * 0.5, l.open.y + (l.open.h - d) * 0.5, d, d), glyph::CARET_RIGHT, IconWeight::Bold, r.on_surface);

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
    let hits = [MediaHit::Shuffle, MediaHit::Previous, MediaHit::PlayPause, MediaHit::Next, MediaHit::Repeat];
    for (i, b) in l.buttons.iter().enumerate() {
        let on = match i {
            0 => media.shuffle,
            2 => media.playing,
            4 => media.repeat != Repeat::Off,
            _ => false,
        };
        let (bg, fg) = match (i, on) {
            (2, _) => (r.primary, r.on_primary),
            (_, true) => (r.primary_container, r.on_primary_container),
            _ => (theme.control(), r.on_surface),
        };
        let radius = if on { b.h * 0.3 } else { b.h * 0.5 };
        crate::pane(scene, theme, *b, Corners::uniform(radius), lit(pop.hover == Some(hits[i]), bg));
        let d = if i == 2 { 24.0 } else { 20.0 } * s;
        iconfont::draw(scene, text, Rect::new(b.x + (b.w - d) * 0.5, b.y + (b.h - d) * 0.5, d, d), glyphs[i], IconWeight::Fill, fg);
        if i == 4 && media.repeat == Repeat::One {
            quads.clear();
            text.layout("1", 1, 10.0 * s, b.x + b.w * 0.5 + 10.0 * s, b.y + b.h * 0.5 - 6.0 * s, fg, quads);
            scene.push_text(quads, Some(*b));
        }
    }
    PopFx::apply(state, scene, start, (l.panel.x + l.panel.w * 0.5, l.panel.y), -crate::pop::SLIDE * s);
}

#[cfg(test)]
mod tests {
    use super::*;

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
