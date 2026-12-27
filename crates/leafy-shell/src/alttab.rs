//! Alt+Tab overlay (Glitter AltTab.qml). Shows MRU window list as a grid of
//! cards; commit focuses the selected window, cancel just closes the overlay.
//! Keyboard handling lives in `Shell::key`; this module owns state + paint + hit.

use leafy_core::layout::Rect;
use leafy_core::state::{Window, WindowId, Wm};
use leafy_core::theme::Theme;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

#[derive(Clone, Debug, Default)]
pub struct AltTab {
    pub open: bool,
    pub wins: Vec<WindowId>,
    pub idx: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltHit {
    Commit(WindowId),
    Cancel,
    None,
}

impl AltTab {
    pub fn is_open(&self) -> bool {
        self.open
    }

    fn order(wm: &Wm) -> Vec<WindowId> {
        let mut ids: Vec<WindowId> = wm
            .windows()
            .iter()
            .filter(|w| !w.closing && !w.transient)
            .map(|w| w.id)
            .collect();
        // MRU first (matches Glitter's focusHistoryID ordering). `wm.history()`
        // is not exposed, so approximate with the focused window at front and
        // keep the rest in current stacking order.
        if let Some(f) = wm.focused() {
            if let Some(pos) = ids.iter().position(|id| *id == f) {
                let id = ids.remove(pos);
                ids.insert(0, id);
            }
        }
        ids
    }

    pub fn step(&mut self, wm: &Wm, dir: i32) {
        if !self.open {
            let wins = Self::order(wm);
            if wins.len() < 2 {
                if let Some(id) = wins.first().copied() {
                    let _ = id; // single window: nothing to switch to
                }
                return;
            }
            self.wins = wins;
            self.idx = if dir > 0 { 1 } else { self.wins.len() - 1 };
            self.open = true;
            return;
        }
        if self.wins.is_empty() {
            self.open = false;
            return;
        }
        let len = self.wins.len() as i32;
        self.idx = ((self.idx as i32 + dir).rem_euclid(len)) as usize;
    }

    pub fn commit(&mut self) -> Option<WindowId> {
        if !self.open {
            return None;
        }
        let id = self.wins.get(self.idx).copied();
        self.open = false;
        self.wins.clear();
        self.idx = 0;
        id
    }

    pub fn cancel(&mut self) {
        self.open = false;
        self.wins.clear();
        self.idx = 0;
    }

    pub fn selected(&self) -> Option<WindowId> {
        if self.open { self.wins.get(self.idx).copied() } else { None }
    }
}

pub struct Layout {
    pub panel: Rect,
    pub card_w: f32,
    pub card_h: f32,
    pub cols: usize,
    pub rows: usize,
    pub cards: Vec<(WindowId, Rect)>,
}

pub fn layout_for(screen: Rect, scale: f32, wins: &[WindowId]) -> Layout {
    let cw = 220.0 * scale;
    let ch = cw * 0.75 + 38.0 * scale;
    let gap = 14.0 * scale;
    let cols = ((screen.w - 120.0 * scale) / (cw + gap)).floor().max(1.0) as usize;
    let cols = cols.min(wins.len().max(1));
    let rows = ((wins.len() + cols - 1) / cols).max(1);
    let panel_w = cols as f32 * cw + (cols.saturating_sub(1)) as f32 * gap + 24.0 * scale;
    let panel_h = rows as f32 * ch + (rows.saturating_sub(1)) as f32 * gap + 24.0 * scale;
    let panel = Rect::new(
        screen.x + (screen.w - panel_w) * 0.5,
        screen.y + (screen.h - panel_h) * 0.5,
        panel_w,
        panel_h,
    );
    let mut cards = Vec::new();
    for (i, id) in wins.iter().copied().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = panel.x + 12.0 * scale + col as f32 * (cw + gap);
        let y = panel.y + 12.0 * scale + row as f32 * (ch + gap);
        cards.push((id, Rect::new(x, y, cw, ch)));
    }
    Layout { panel, card_w: cw, card_h: ch, cols, rows, cards }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> AltHit {
    if !layout.panel.contains(x, y) {
        return AltHit::Cancel; // click outside cancels, like QML MouseArea on backdrop
    }
    for (id, rect) in &layout.cards {
        if rect.contains(x, y) {
            return AltHit::Commit(*id);
        }
    }
    AltHit::None
}

fn window_label(w: Option<&Window>) -> String {
    let Some(w) = w else { return String::new() };
    if !w.title.is_empty() { w.title.clone() } else if !w.app_id.is_empty() { w.app_id.clone() } else { leafy_core::i18n::t("Window").into() }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    at: &AltTab,
    wm: &Wm,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !at.open || at.wins.is_empty() {
        return;
    }
    let layout = layout_for(screen, scale, &at.wins);
    let radius = (theme.panel_radius() + 8.0) * scale;

    // Dim backdrop (Glitter overlay is transparent but modal; dim makes it legible).
    scene.push_solid(screen, 0.0, theme.roles.scrim.with_alpha(0.28));
    // Panel.
    scene.push_shadow_off(layout.panel, 10.0 * scale,
        radius,
        leafy_core::Color::BLACK.with_alpha(0.35),
        24.0 * scale,
    );
    scene.push_glass(layout.panel, radius, crate::panel_glass(theme, theme.roles.container, 0.96));

    for (i, (id, rect)) in layout.cards.iter().enumerate() {
        let cur = i == at.idx;
        let col = i % layout.cols;
        let row = i / layout.cols;
        let first_col = col == 0;
        let last_col = col + 1 == layout.cols || i + 1 == at.wins.len();
        let first_row = row == 0;
        let last_row = row + 1 == layout.rows;
        let big = 28.0 * scale;
        let small = 7.0 * scale;
        let corners = if cur {
            Corners::uniform(22.0 * scale)
        } else {
            Corners {
                tl: if first_row && first_col { big } else { small },
                tr: if first_row && last_col { big } else { small },
                br: if last_row && last_col { big } else { small },
                bl: if last_row && first_col { big } else { small },
            }
        };
        // Glitter AltTab.qml: selected = soft(accent, 0.45), idle = soft(base, 0.55).
        // A soft wash, never a saturated fill — and no stripe anywhere.
        let bg = if cur {
            theme.roles.primary.with_alpha(0.45)
        } else {
            theme.roles.surface.with_alpha(0.55)
        };
        scene.push_solid_corners(*rect, corners, bg);

        // Under the live picture (`thumbs`, drawn by the compositor): a calm
        // surface_dim pane with the window's own title centred in it, which
        // is what shows where there is no picture (the software preview).
        // No accent strip — Glitter has none.
        let label = window_label(wm.window(*id));
        let preview = preview_rect(*rect, &layout, scale);
        let prev_r = preview_radius(cur, scale);
        scene.push_solid(preview, prev_r, theme.roles.surface_dim.with_alpha(0.9));
        if !label.is_empty() {
            quads.clear();
            let tcol = if cur {
                theme.roles.on_surface
            } else {
                theme.roles.on_surface_variant
            };
            let px = 13.0 * scale;
            let tw = text.measure(&label, 0, px).min(preview.w - 24.0 * scale);
            let tx = preview.x + (preview.w - tw) * 0.5;
            let ty = preview.y + preview.h * 0.5 + px * 0.35;
            text.layout(&label, 0, px, tx, ty, tcol, quads);
            scene.push_text(quads, Some(preview));
        }

        // Label.
        quads.clear();
        text.layout(&label, 0, 13.0 * scale, rect.x + 14.0 * scale, rect.bottom() - 12.0 * scale, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(*rect));
    }
}

fn preview_rect(card: Rect, layout: &Layout, scale: f32) -> Rect {
    Rect::new(card.x + 8.0 * scale, card.y + 8.0 * scale, card.w - 16.0 * scale, layout.card_w * 0.75 - 8.0 * scale)
}

fn preview_radius(selected: bool, scale: f32) -> f32 {
    if selected { 14.0 * scale } else { 10.0 * scale }
}

/// Live window pictures for the cards, like Glitter's ScreencopyView: each
/// whole window fitted into its card's preview, rounded like it.
pub fn thumbs(at: &AltTab, wm: &Wm, screen: Rect, scale: f32, backing: leafy_core::Color) -> Vec<crate::recents::Thumb> {
    if !at.open || at.wins.is_empty() {
        return Vec::new();
    }
    let layout = layout_for(screen, scale, &at.wins);
    layout
        .cards
        .iter()
        .enumerate()
        .filter_map(|(i, (id, card))| {
            let w = wm.window(*id)?;
            let pic = preview_rect(*card, &layout, scale);
            let (ww, wh) = (w.rect.w.max(1.0), w.rect.h.max(1.0));
            let f = (pic.w / ww).min(pic.h / wh);
            let (tw, th) = (ww * f, wh * f);
            let rect = Rect::new(pic.x + (pic.w - tw) * 0.5, pic.y + (pic.h - th) * 0.5, tw, th);
            Some(crate::recents::Thumb {
                id: *id,
                rect,
                pic,
                clip: pic,
                radius: preview_radius(i == at.idx, scale),
                bounds: screen,
                alpha: 1.0,
                backing,
                glass: None,
                hole: (Rect::default(), 0.0),
                pill: (Rect::default(), 0.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafy_core::state::Wm;

    #[test]
    fn every_card_gets_the_whole_window_inside_its_preview() {
        let mut wm = Wm::new(4);
        let a = wm.open("a", "A");
        let b = wm.open("b", "B");
        let mut at = AltTab::default();
        at.step(&wm, 1);
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let thumbs = thumbs(&at, &wm, screen, 1.0, leafy_core::Color::BLACK);
        assert_eq!(thumbs.len(), 2);
        for t in &thumbs {
            assert!([a, b].contains(&t.id));
            assert!(t.rect.x >= t.pic.x - 0.01 && t.rect.right() <= t.pic.right() + 0.01, "{t:?}");
            assert!(t.rect.y >= t.pic.y - 0.01 && t.rect.bottom() <= t.pic.bottom() + 0.01, "{t:?}");
        }
        at.cancel();
        assert!(super::thumbs(&at, &wm, screen, 1.0, leafy_core::Color::BLACK).is_empty());
    }

    #[test]
    fn step_opens_and_wraps() {
        let mut wm = Wm::new(4);
        wm.open("a", "A");
        wm.open("b", "B");
        wm.open("c", "C");
        let mut at = AltTab::default();
        at.step(&wm, 1);
        assert!(at.open);
        assert_eq!(at.wins.len(), 3);
        assert_eq!(at.idx, 1);
        at.step(&wm, 1);
        assert_eq!(at.idx, 2);
        at.step(&wm, 1);
        assert_eq!(at.idx, 0);
    }

    #[test]
    fn commit_returns_selected_and_closes() {
        let mut wm = Wm::new(4);
        let a = wm.open("a", "A");
        let _b = wm.open("b", "B");
        let mut at = AltTab::default();
        at.step(&wm, 1);
        // MRU order puts the focused window (b) first, so the first Alt+Tab
        // step lands on a — the window we actually want to switch to.
        assert_eq!(at.selected(), Some(a));
        let got = at.commit();
        assert_eq!(got, Some(a));
        assert!(!at.open);
        assert!(at.wins.is_empty());
    }

    #[test]
    fn layout_centers_panel() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0, &[1, 2, 3]);
        assert!(l.panel.x > 100.0);
        assert!(l.panel.y > 100.0);
        assert_eq!(l.cards.len(), 3);
    }
}
