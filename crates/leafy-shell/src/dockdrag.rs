//! Moving the dock's icons: the pressed one follows the pointer along the
//! bar, the others make room for it, and the new order is kept in the pins.

use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_render::Rect;
use std::collections::HashMap;
use std::time::Instant;

const SPRING: Spring = Spring::token(tokens::GLITTER_SEG_PRESS);

/// A held tile.
pub struct Held {
    pub app: usize,
    pub since: Instant,
    pub moving: bool,
    start: f32,
    at: f32,
    home: usize,
    /// The tiles' places along the bar, and the apps now in them.
    slots: Vec<f32>,
    pub order: Vec<usize>,
    vertical: bool,
}

#[derive(Default)]
pub struct DockDrag {
    pub held: Option<Held>,
    /// How far each app still is from its place.
    off: HashMap<usize, SpringState>,
}

impl DockDrag {
    /// `tiles` are the dock's tiles in their order.
    pub fn press(&mut self, app: usize, tiles: &[(usize, Rect)], vertical: bool, x: f32, y: f32) {
        let Some(home) = tiles.iter().position(|t| t.0 == app) else { return };
        let start = if vertical { y } else { x };
        self.held = Some(Held {
            app,
            since: Instant::now(),
            moving: false,
            start,
            at: start,
            home,
            slots: tiles.iter().map(|(_, r)| if vertical { r.y } else { r.x }).collect(),
            order: tiles.iter().map(|t| t.0).collect(),
            vertical,
        });
    }

    /// True when the pointer belongs to a held tile.
    pub fn motion(&mut self, x: f32, y: f32, slop: f32) -> bool {
        let Some(h) = self.held.as_mut() else { return false };
        h.at = if h.vertical { y } else { x };
        h.moving |= (h.at - h.start).abs() > slop;
        if !h.moving {
            return true;
        }
        let here = h.slots[h.home] + h.at - h.start;
        let to = (0..h.slots.len()).min_by(|a, b| (h.slots[*a] - here).abs().total_cmp(&(h.slots[*b] - here).abs())).unwrap_or(h.home);
        let from = h.order.iter().position(|a| *a == h.app).unwrap_or(to);
        if from != to {
            let old = h.order.clone();
            let app = h.order.remove(from);
            h.order.insert(to, app);
            for (i, a) in old.iter().enumerate().filter(|(_, a)| **a != h.app) {
                let now = h.order.iter().position(|b| b == a).unwrap_or(i);
                if now != i {
                    let s = self.off.entry(*a).or_insert_with(|| SpringState::at(0.0));
                    s.position += h.slots[i] - h.slots[now];
                    s.set_target(0.0);
                }
            }
        }
        true
    }

    /// Lets go: the app and, when it was moved, the new order.
    pub fn release(&mut self) -> Option<(usize, Option<Vec<usize>>)> {
        let left = self.held.as_ref().map(|h| self.offset(h.app))?;
        let h = self.held.take()?;
        if !h.moving {
            return Some((h.app, None));
        }
        let mut s = SpringState::at(left);
        s.set_target(0.0);
        self.off.insert(h.app, s);
        Some((h.app, Some(h.order)))
    }

    /// The order to draw, while a tile is being moved.
    pub fn order(&self) -> Option<&[usize]> {
        self.held.as_ref().filter(|h| h.moving).map(|h| h.order.as_slice())
    }

    /// The moved tile.
    pub fn lifted(&self) -> Option<usize> {
        self.held.as_ref().filter(|h| h.moving).map(|h| h.app)
    }

    /// How far along the bar an app is drawn from its place.
    pub fn offset(&self, app: usize) -> f32 {
        match &self.held {
            Some(h) if h.moving && h.app == app => {
                let now = h.order.iter().position(|a| *a == app).unwrap_or(h.home);
                let (first, last) = (h.slots[0], h.slots[h.slots.len() - 1]);
                (h.slots[h.home] + h.at - h.start).clamp(first, last) - h.slots[now]
            }
            _ => self.off.get(&app).map_or(0.0, |s| s.position),
        }
    }

    pub fn tick(&mut self, dt: f32, animate: bool) {
        self.off.retain(|_, s| {
            s.update(SPRING, dt);
            animate && s.is_moving()
        });
    }

    pub fn is_moving(&self) -> bool {
        self.held.is_some() || !self.off.is_empty()
    }
}

/// The dock's pins after a move. `pins` holds each written pin with the app
/// it finds; one that finds none stays, at the end. An app that only runs is
/// pinned when it was dropped among the pinned ones.
pub fn pins_after(order: &[usize], moved: usize, moved_id: &str, pins: &[(String, Option<usize>)]) -> Vec<String> {
    let of = |app: usize| pins.iter().find(|p| p.1 == Some(app)).map(|p| p.0.clone());
    let at = order.iter().position(|a| *a == moved).unwrap_or(0);
    let among = order[at..].iter().skip(1).any(|a| of(*a).is_some());
    let mut out: Vec<String> = order
        .iter()
        .filter_map(|a| of(*a).or_else(|| (*a == moved && among).then(|| moved_id.to_string())))
        .collect();
    out.extend(pins.iter().filter(|p| !p.1.is_some_and(|a| order.contains(&a))).map(|p| p.0.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_moves_and_the_others_make_room() {
        let tiles: Vec<(usize, Rect)> = [7, 8, 9].iter().enumerate().map(|(i, a)| (*a, Rect::new(i as f32 * 50.0, 0.0, 40.0, 40.0))).collect();
        let mut d = DockDrag::default();
        d.press(7, &tiles, false, 20.0, 20.0);
        assert!(d.motion(22.0, 20.0, 6.0) && d.order().is_none());
        assert_eq!(d.release(), Some((7, None)), "a click");
        d.press(7, &tiles, false, 20.0, 20.0);
        d.motion(75.0, 20.0, 6.0);
        assert_eq!(d.order(), Some(&[8, 7, 9][..]));
        assert_eq!((d.offset(7), d.offset(8)), (5.0, 50.0));
        assert_eq!(d.release(), Some((7, Some(vec![8, 7, 9]))));
        for _ in 0..200 {
            d.tick(0.016, true);
        }
        assert!(!d.is_moving());
    }

    #[test]
    fn pins_follow_the_new_order() {
        let pins = [("zen|firefox".to_string(), Some(1)), ("gone".to_string(), None), ("kitty".to_string(), Some(2))];
        assert_eq!(pins_after(&[2, 1, 5], 2, "kitty", &pins), ["kitty", "zen|firefox", "gone"]);
        assert_eq!(pins_after(&[1, 5, 2], 5, "gimp", &pins), ["zen|firefox", "gimp", "kitty", "gone"]);
        assert_eq!(pins_after(&[1, 2, 5], 5, "gimp", &pins), ["zen|firefox", "kitty", "gone"], "still only running");
    }
}
