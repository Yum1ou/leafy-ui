//! Memory game: 4x4 pairs on the shared window model. Deterministic layout,
//! real win state, restart reshuffles with a changing seed.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

pub const COLS: usize = 4;
pub const ROWS: usize = 4;

fn shuffled(seed: u64) -> Vec<u8> {
    // 8 symbols x2, Fisher-Yates with a tiny LCG (no rand dependency).
    let mut deck: Vec<u8> = (0..8).flat_map(|s| [s, s]).collect();
    let mut state = seed.wrapping_add(0x9E3779B97F4A7C15);
    for i in (1..deck.len()).rev() {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = ((state >> 33) as usize) % (i + 1);
        deck.swap(i, j);
    }
    deck
}

#[derive(Clone, Debug)]
pub struct GamePanel {
    pub open: bool,
    pub deck: Vec<u8>,
    pub face_up: [bool; 16],
    pub matched: [bool; 16],
    pub first: Option<usize>,
    pub moves: u32,
    pub matched_pairs: u8,
    pub rows: Vec<Rect>,
}

impl Default for GamePanel {
    fn default() -> Self {
        let mut g = Self { open: false, deck: Vec::new(), face_up: [false; 16], matched: [false; 16], first: None, moves: 0, matched_pairs: 0, rows: Vec::new() };
        g.restart(1);
        g
    }
}

impl GamePanel {
    pub fn restart(&mut self, seed: u64) {
        self.deck = shuffled(seed);
        self.face_up = [false; 16];
        self.matched = [false; 16];
        self.first = None;
        self.moves = 0;
        self.matched_pairs = 0;
    }
    pub fn won(&self) -> bool { self.matched_pairs as usize == 8 }
    pub fn flip(&mut self, idx: usize) {
        if idx >= 16 || self.matched[idx] || self.face_up[idx] { return; }
        match self.first {
            None => { self.face_up[idx] = true; self.first = Some(idx); }
            Some(f) => {
                self.face_up[idx] = true;
                self.moves += 1;
                if self.deck[f] == self.deck[idx] {
                    self.matched[f] = true; self.matched[idx] = true;
                    self.matched_pairs += 1;
                } else {
                    self.face_up[f] = false; self.face_up[idx] = false;
                }
                self.first = None;
            }
        }
    }
}

pub struct Layout { pub panel: Rect, pub close: Rect, pub restart: Rect, pub board: Rect, pub status: Rect, pub cells: Vec<Rect> }

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (560.0 * scale).min(screen.w * 0.9);
    let h = (640.0 * scale).min(screen.h * 0.86);
    let panel = Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + (screen.h - h) * 0.5, w, h);
    let pad = 20.0 * scale;
    let board_w = (panel.w - pad * 2.0).min(440.0 * scale);
    let board_x = panel.x + (panel.w - board_w) * 0.5;
    let gap = 10.0 * scale;
    let cell = (board_w - gap * (COLS as f32 - 1.0)) / COLS as f32;
    let mut cells = Vec::with_capacity(16);
    for r in 0..ROWS {
        for c in 0..COLS {
            cells.push(Rect::new(board_x + c as f32 * (cell + gap), panel.y + 96.0 * scale + r as f32 * (cell + gap), cell, cell));
        }
    }
    Layout {
        close: Rect::new(panel.right() - 40.0 * scale, panel.y + 12.0 * scale, 28.0 * scale, 28.0 * scale),
        restart: Rect::new(panel.x + pad, panel.y + 52.0 * scale, 110.0 * scale, 32.0 * scale),
        board: Rect::new(board_x, panel.y + 96.0 * scale, board_w, cell * ROWS as f32 + gap * (ROWS as f32 - 1.0)),
        status: Rect::new(panel.x + pad, panel.bottom() - 44.0 * scale, panel.w - pad * 2.0, 28.0 * scale),
        cells, panel,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameHit { Close, Restart, Cell(usize), Outside, Chrome }

pub fn hit(layout: &Layout, x: f32, y: f32) -> GameHit {
    if !layout.panel.contains(x, y) { return GameHit::Outside; }
    if layout.close.contains(x, y) { return GameHit::Close; }
    if layout.restart.contains(x, y) { return GameHit::Restart; }
    for (i, cell) in layout.cells.iter().enumerate() { if cell.contains(x, y) { return GameHit::Cell(i); } }
    GameHit::Chrome
}

const GLYPHS: [&str; 8] = ["●", "■", "▲", "◆", "★", "♥", "✚", "⬟"];

#[allow(clippy::too_many_arguments)]
pub fn paint(panel: &GamePanel, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    if !panel.open { return; }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (24.0 * scale).max(12.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h), corner, Color::BLACK.with_alpha(0.35), 28.0 * scale);
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.container_high, 0.88));
    quads.clear();
    text.layout("Memory", 1, 15.0 * scale, rect.x + 20.0 * scale, rect.y + 32.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.close, layout.close.h * 0.5, theme.roles.container_low.with_alpha(0.7));
    quads.clear();
    text.layout("x", 1, 12.0 * scale, layout.close.x + layout.close.w * 0.5 - 3.5 * scale, layout.close.y + layout.close.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.restart, 10.0 * scale, theme.roles.primary_container.with_alpha(0.85));
    quads.clear();
    text.layout("Restart", 0, 12.0 * scale, layout.restart.x + 12.0 * scale, layout.restart.y + layout.restart.h * 0.5 + 4.0 * scale, theme.roles.on_primary_container, quads);
    scene.push_text(quads, Some(rect));
    for (i, cell) in layout.cells.iter().enumerate() {
        let up = panel.face_up[i] || panel.matched[i];
        let bg = if panel.matched[i] { theme.roles.primary_container.with_alpha(0.8) } else if up { theme.roles.container_low.with_alpha(0.9) } else { theme.roles.surface.with_alpha(0.65) };
        scene.push_solid(*cell, 14.0 * scale, bg);
        if up {
            let sym = panel.deck.get(i).map(|&s| GLYPHS[(s as usize) % 8]).unwrap_or("?");
            quads.clear();
            let px = 26.0 * scale;
            let w = text.measure(sym, 0, px);
            text.layout(sym, 0, px, cell.x + (cell.w - w) * 0.5, cell.y + cell.h * 0.5 + px * 0.35, theme.roles.on_primary_container, quads);
            scene.push_text(quads, Some(*cell));
        }
    }
    quads.clear();
    let status = if panel.won() { format!("You won in {} moves — press Restart", panel.moves) } else { format!("Moves: {}   Pairs: {}/8", panel.moves, panel.matched_pairs) };
    text.layout(&status, 0, 13.0 * scale, layout.status.x, layout.status.y + 18.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(layout.status));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deck_has_eight_pairs() {
        let g = GamePanel::default();
        assert_eq!(g.deck.len(), 16);
        for s in 0..8u8 { assert_eq!(g.deck.iter().filter(|&&v| v == s).count(), 2); }
    }
    #[test]
    fn matching_pair_stays_and_scores() {
        let mut g = GamePanel::default();
        let (a, b) = {
            let a = g.deck[0];
            let b = (1..16).find(|&i| g.deck[i] == a).unwrap();
            (0, b)
        };
        g.flip(a); g.flip(b);
        assert!(g.matched[a] && g.matched[b]);
        assert_eq!(g.matched_pairs, 1);
    }
    #[test]
    fn wrong_pair_flips_back() {
        let mut g = GamePanel::default();
        let b = (1..16).find(|&i| g.deck[i] != g.deck[0]).unwrap();
        g.flip(0); g.flip(b);
        assert!(!g.matched[0] && !g.face_up[0] && !g.face_up[b]);
    }
    #[test]
    fn full_game_wins() {
        let mut g = GamePanel::default();
        for s in 0..8u8 {
            let idx: Vec<usize> = g.deck.iter().enumerate().filter(|(_, &v)| v == s).map(|(i, _)| i).collect();
            g.flip(idx[0]); g.flip(idx[1]);
        }
        assert!(g.won());
    }
}
