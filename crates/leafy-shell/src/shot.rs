//! Screenshots, the shell's part: picking a region (Super+Print), the
//! white flash of the capture and the preview that pops up in the corner
//! afterwards, like Android's (tap it to open the picture, ✕ or wait to put
//! it away). The compositor takes the picture and saves it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::png::Image;
use leafy_render::text::{TextEngine, TextQuad};
use leafy_render::Scene;

use crate::iconfont::{self, glyph};

/// How long the preview stays when left alone (Android: ~6 s).
const PREVIEW_FOR: Duration = Duration::from_secs(6);
const SLIDE: f32 = 0.28;
const FLASH: f32 = 0.22;

/// A saved screenshot waiting in the corner.
pub struct Preview {
    pub path: PathBuf,
    pub image: Arc<Image>,
    shown: Instant,
    /// Put away (✕, a tap, a timeout): slides out from here.
    leaving: Option<Instant>,
}

#[derive(Default)]
pub struct ShotUi {
    /// Super+Print: the next drag picks the area.
    pub picking: bool,
    /// …or rather: the next click picks a pixel's colour.
    pub color: bool,
    drag: Option<((f32, f32), (f32, f32))>,
    flash: Option<Instant>,
    pub preview: Option<Preview>,
    /// Pointer over the preview: it stays.
    hover: bool,
}

/// What a press on the screenshot UI did.
#[derive(Clone, Debug, PartialEq)]
pub enum ShotHit {
    None,
    /// The press belongs to the picker (it drags).
    Picking,
    /// Open the picture.
    Open(PathBuf),
    /// Show it among the files.
    Folder(PathBuf),
    /// Put the preview away.
    Dismiss,
}

/// Preview geometry: the picture, its ✕ and the two chips beside it.
pub struct PreviewLayout {
    pub card: Rect,
    pub close: Rect,
    pub open: Rect,
    pub folder: Rect,
}

impl ShotUi {
    pub fn start_picking(&mut self) {
        self.picking = true;
        self.color = false;
        self.drag = None;
    }

    pub fn start_color(&mut self) {
        self.start_picking();
        self.color = true;
    }

    pub fn cancel(&mut self) {
        self.picking = false;
        self.color = false;
        self.drag = None;
    }

    /// The picture was just taken: flash.
    pub fn flash(&mut self, now: Instant) {
        self.flash = Some(now);
    }

    /// A new shot is about to be taken: the old preview must not be in it.
    pub fn clear_preview(&mut self) {
        self.preview = None;
        self.hover = false;
    }

    pub fn show(&mut self, path: PathBuf, image: Arc<Image>, now: Instant) {
        self.preview = Some(Preview { path, image, shown: now, leaving: None });
        self.hover = false;
    }

    pub fn dismiss(&mut self, now: Instant) {
        if let Some(p) = self.preview.as_mut() {
            if p.leaving.is_none() {
                p.leaving = Some(now);
            }
        }
    }

    pub fn press(&mut self, x: f32, y: f32) {
        if self.picking {
            self.drag = Some(((x, y), (x, y)));
        }
    }

    pub fn motion(&mut self, x: f32, y: f32) {
        if let Some((_, cur)) = self.drag.as_mut() {
            *cur = (x, y);
        }
    }

    /// The drag ended: the picked area (`None` for a click with no area,
    /// which keeps picking).
    pub fn release(&mut self, x: f32, y: f32) -> Option<Rect> {
        let ((x0, y0), _) = self.drag.take()?;
        let r = Rect::new(x0.min(x), y0.min(y), (x - x0).abs(), (y - y0).abs());
        if r.w < 4.0 || r.h < 4.0 {
            return None;
        }
        self.picking = false;
        Some(r)
    }

    /// The selection being dragged.
    pub fn selection(&self) -> Option<Rect> {
        let ((x0, y0), (x1, y1)) = self.drag?;
        Some(Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()))
    }

    /// Something to animate (flash, slide, the timeout).
    pub fn is_animating(&self, now: Instant) -> bool {
        self.flash.is_some_and(|t| now.duration_since(t).as_secs_f32() < FLASH)
            || self.preview.as_ref().is_some_and(|p| {
                p.leaving.is_some() || now.duration_since(p.shown).as_secs_f32() < SLIDE
            })
    }

    /// Housekeeping once a frame: the preview leaves after its time, and is
    /// dropped once it slid out.
    pub fn tick(&mut self, now: Instant) {
        if self.flash.is_some_and(|t| now.duration_since(t).as_secs_f32() >= FLASH) {
            self.flash = None;
        }
        let hover = self.hover;
        if let Some(p) = self.preview.as_mut() {
            if p.leaving.is_none() && !hover && now.duration_since(p.shown) >= PREVIEW_FOR {
                p.leaving = Some(now);
            }
            if p.leaving.is_some_and(|t| now.duration_since(t).as_secs_f32() >= SLIDE) {
                self.preview = None;
            }
        }
    }

    /// When the preview must be looked at again (its timeout).
    pub fn next_deadline(&self) -> Option<Instant> {
        let p = self.preview.as_ref()?;
        Some(p.leaving.map_or(p.shown + PREVIEW_FOR, |t| t + Duration::from_secs_f32(SLIDE)))
    }

    pub fn captures(&self, screen: Rect, scale: f32, x: f32, y: f32) -> bool {
        self.picking || self.preview_layout(screen, scale).is_some_and(|l| l.card.contains(x, y) || l.open.contains(x, y) || l.folder.contains(x, y))
    }

    pub fn pointer_over(&mut self, screen: Rect, scale: f32, x: f32, y: f32) {
        self.hover = self.preview_layout(screen, scale).is_some_and(|l| {
            l.card.contains(x, y) || l.open.contains(x, y) || l.folder.contains(x, y)
        });
    }

    pub fn hit(&self, screen: Rect, scale: f32, x: f32, y: f32) -> ShotHit {
        if self.picking {
            return ShotHit::Picking;
        }
        let (Some(l), Some(p)) = (self.preview_layout(screen, scale), self.preview.as_ref()) else {
            return ShotHit::None;
        };
        if l.close.contains(x, y) {
            ShotHit::Dismiss
        } else if l.card.contains(x, y) || l.open.contains(x, y) {
            ShotHit::Open(p.path.clone())
        } else if l.folder.contains(x, y) {
            ShotHit::Folder(p.path.clone())
        } else {
            ShotHit::None
        }
    }

    /// Bottom-left like Android, the picture at most 180 px wide or 220 px
    /// tall, the chips to its right.
    pub fn preview_layout(&self, screen: Rect, scale: f32) -> Option<PreviewLayout> {
        let p = self.preview.as_ref()?;
        let (iw, ih) = (p.image.width.max(1) as f32, p.image.height.max(1) as f32);
        let k = (180.0 * scale / iw).min(220.0 * scale / ih);
        let (w, h) = ((iw * k).round(), (ih * k).round());
        let margin = 24.0 * scale;
        let card = Rect::new(screen.x + margin, screen.bottom() - margin - h - 64.0 * scale, w, h);
        let close_d = 28.0 * scale;
        let close = Rect::new(card.x - close_d * 0.35, card.y - close_d * 0.35, close_d, close_d);
        let chip_h = 40.0 * scale;
        // Wide enough for the longer label ("Pokaż w plikach").
        let chip_w = 172.0 * scale;
        let open = Rect::new(card.right() + 12.0 * scale, card.bottom() - chip_h * 2.0 - 8.0 * scale, chip_w, chip_h);
        let folder = Rect::new(open.x, card.bottom() - chip_h, chip_w, chip_h);
        Some(PreviewLayout { card, close, open, folder })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        screen: Rect,
        theme: &Theme,
        weight: leafy_core::config::IconWeight,
        text: &mut TextEngine,
        quads: &mut Vec<TextQuad>,
        scene: &mut Scene,
        scale: f32,
        now: Instant,
    ) {
        if self.picking {
            paint_picker(self.selection(), self.color, screen, theme, text, quads, scene, scale);
        }
        if let (Some(p), Some(l)) = (self.preview.as_ref(), self.preview_layout(screen, scale)) {
            // Slides in from the left edge and back out.
            let t_in = (now.duration_since(p.shown).as_secs_f32() / SLIDE).clamp(0.0, 1.0);
            let t_out = p.leaving.map_or(0.0, |t| (now.duration_since(t).as_secs_f32() / SLIDE).clamp(0.0, 1.0));
            let ease = |t: f32| 1.0 - (1.0 - t).powi(3);
            let off = -(l.card.right() + 200.0 * scale - screen.x) * ((1.0 - ease(t_in)) + ease(t_out));
            let alpha = (ease(t_in) * (1.0 - t_out)).clamp(0.0, 1.0);
            let mv = |r: Rect| Rect::new(r.x + off, r.y, r.w, r.h);
            let start = scene.cmds.len();
            let card = mv(l.card);
            let radius = 16.0 * scale;
            scene.push_shadow_off(card, 6.0 * scale, radius, Color::BLACK.with_alpha(0.4), 20.0 * scale);
            // A thin light rim, so a dark picture still reads as a card.
            let rim = 3.0 * scale;
            scene.push_solid(Rect::new(card.x - rim, card.y - rim, card.w + rim * 2.0, card.h + rim * 2.0), radius + rim, theme.roles.surface_bright);
            scene.push_image(card, radius, p.image.clone());
            for (r, label, icon) in [(mv(l.open), "Open", glyph::IMAGE), (mv(l.folder), "Show in Files", glyph::FOLDER)] {
                scene.push_shadow_off(r, 3.0 * scale, r.h * 0.5, Color::BLACK.with_alpha(0.3), 10.0 * scale);
                crate::pane(scene, theme, r, leafy_render::Corners::uniform(r.h * 0.5), theme.roles.secondary_container);
                let fg = theme.roles.on_secondary_container;
                let d = 18.0 * scale;
                iconfont::draw(scene, text, Rect::new(r.x + 12.0 * scale, r.y + (r.h - d) * 0.5, d, d), icon, weight, fg);
                quads.clear();
                let label = leafy_core::i18n::t(label);
                text.layout(label, 1, 13.0 * scale, r.x + 36.0 * scale, r.y + r.h * 0.5 + 4.5 * scale, fg, quads);
                scene.push_text(quads, Some(r));
            }
            let close = mv(l.close);
            crate::pane(scene, theme, close, leafy_render::Corners::uniform(close.w * 0.5), theme.roles.container_highest);
            let d = 14.0 * scale;
            iconfont::draw(
                scene,
                text,
                Rect::new(close.x + (close.w - d) * 0.5, close.y + (close.h - d) * 0.5, d, d),
                glyph::X,
                iconfont::stroke_weight(weight),
                theme.roles.on_surface,
            );
            scene.fade_from(start, alpha);
        }
        if let Some(t) = self.flash {
            let k = (now.duration_since(t).as_secs_f32() / FLASH).clamp(0.0, 1.0);
            scene.push_solid(screen, 0.0, Color::WHITE.with_alpha(0.55 * (1.0 - k)));
        }
    }
}

fn paint_picker(sel: Option<Rect>, color: bool, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    let dim = Color::BLACK.with_alpha(0.45);
    match sel {
        // Everything but the area is dimmed.
        Some(r) => {
            let r = r.intersection(screen);
            scene.push_solid(Rect::new(screen.x, screen.y, screen.w, (r.y - screen.y).max(0.0)), 0.0, dim);
            scene.push_solid(Rect::new(screen.x, r.bottom(), screen.w, (screen.bottom() - r.bottom()).max(0.0)), 0.0, dim);
            scene.push_solid(Rect::new(screen.x, r.y, (r.x - screen.x).max(0.0), r.h), 0.0, dim);
            scene.push_solid(Rect::new(r.right(), r.y, (screen.right() - r.right()).max(0.0), r.h), 0.0, dim);
            let b = 2.0 * scale;
            let c = theme.roles.primary;
            scene.push_solid(Rect::new(r.x - b, r.y - b, r.w + b * 2.0, b), 0.0, c);
            scene.push_solid(Rect::new(r.x - b, r.bottom(), r.w + b * 2.0, b), 0.0, c);
            scene.push_solid(Rect::new(r.x - b, r.y, b, r.h), 0.0, c);
            scene.push_solid(Rect::new(r.right(), r.y, b, r.h), 0.0, c);
            // Size in pixels under the area.
            let label = format!("{} × {}", r.w.round(), r.h.round());
            quads.clear();
            let px = 12.0 * scale;
            let tw = text.measure(&label, 1, px);
            let pill = Rect::new(r.x + (r.w - tw) * 0.5 - 10.0 * scale, (r.bottom() + 8.0 * scale).min(screen.bottom() - 28.0 * scale), tw + 20.0 * scale, 24.0 * scale);
            scene.push_solid(pill, pill.h * 0.5, theme.roles.inverse_surface);
            text.layout(&label, 1, px, pill.x + 10.0 * scale, pill.y + 16.5 * scale, theme.roles.inverse_on_surface, quads);
            scene.push_text(quads, Some(pill));
        }
        // Colours are judged as they are.
        None if color => {}
        None => scene.push_solid(screen, 0.0, dim),
    }
    // What to do, at the top.
    quads.clear();
    let hint = leafy_core::i18n::t(if color { "Click a colour · Esc cancels" } else { "Drag to select an area · Esc cancels" });
    let px = 14.0 * scale;
    let tw = text.measure(hint, 1, px);
    let pill = Rect::new(screen.x + (screen.w - tw) * 0.5 - 18.0 * scale, screen.y + 56.0 * scale, tw + 36.0 * scale, 36.0 * scale);
    scene.push_solid(pill, pill.h * 0.5, theme.roles.inverse_surface);
    text.layout(hint, 1, px, pill.x + 18.0 * scale, pill.y + 23.0 * scale, theme.roles.inverse_on_surface, quads);
    scene.push_text(quads, Some(pill));
}

/// Where screenshots go: `Pictures/Screenshots` (the XDG pictures folder,
/// `Obrazy` on a Polish system), named like Android's.
pub fn shot_path(now: &crate::datetime::DateTime) -> PathBuf {
    let dir = pictures_dir().join("Screenshots");
    dir.join(format!(
        "Screenshot_{:04}{:02}{:02}-{:02}{:02}{:02}.png",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    ))
}

fn pictures_dir() -> PathBuf {
    leafy_core::paths::user_dir("PICTURES", "Pictures")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_picks_the_area_and_a_click_keeps_picking() {
        let mut s = ShotUi::default();
        s.start_picking();
        s.press(100.0, 100.0);
        assert_eq!(s.release(101.0, 101.0), None);
        assert!(s.picking, "a click is no area");
        s.press(300.0, 200.0);
        s.motion(120.0, 80.0);
        assert_eq!(s.selection(), Some(Rect::new(120.0, 80.0, 180.0, 120.0)));
        assert_eq!(s.release(120.0, 80.0), Some(Rect::new(120.0, 80.0, 180.0, 120.0)));
        assert!(!s.picking);
    }

    #[test]
    fn the_preview_goes_away_by_itself_unless_the_pointer_is_on_it() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let mut s = ShotUi::default();
        let t0 = Instant::now();
        let image = Arc::new(Image { width: 160, height: 90, rgba: vec![0; 160 * 90 * 4] });
        s.show(PathBuf::from("/tmp/x.png"), image, t0);
        let l = s.preview_layout(screen, 1.0).unwrap();
        assert!(l.card.x >= 0.0 && l.card.bottom() <= screen.bottom());
        let (cx, cy) = (l.card.x + l.card.w * 0.5, l.card.y + l.card.h * 0.5);
        assert_eq!(s.hit(screen, 1.0, cx, cy), ShotHit::Open(PathBuf::from("/tmp/x.png")));
        assert_eq!(s.hit(screen, 1.0, l.close.x + l.close.w * 0.5, l.close.y + l.close.h * 0.5), ShotHit::Dismiss);
        s.pointer_over(screen, 1.0, l.card.x + 5.0, l.card.y + 5.0);
        s.tick(t0 + Duration::from_secs(10));
        assert!(s.preview.is_some(), "kept while the pointer is on it");
        s.pointer_over(screen, 1.0, 800.0, 100.0);
        s.tick(t0 + Duration::from_secs(10));
        s.tick(t0 + Duration::from_secs(11));
        assert!(s.preview.is_none());
    }

    #[test]
    fn screenshots_are_named_like_androids() {
        let now = crate::datetime::DateTime { year: 2026, month: 12, day: 23, hour: 9, minute: 5, second: 7, weekday: 3, utc_offset: 0 };
        let p = shot_path(&now);
        assert!(p.ends_with("Screenshots/Screenshot_20261223-090507.png"), "{p:?}");
    }
}
