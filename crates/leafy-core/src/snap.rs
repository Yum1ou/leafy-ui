//! Snap zones for dragging a window to an edge.
//!
//! Ported from Claude's `glitter-wm::geometry`: halves and quarters tile the
//! work area exactly, and the drop target is picked from the pointer, not from
//! the window's own rect — that is what makes "drag to the top edge" mean
//! maximize instead of guessing from an offset.

use crate::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapZone {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl SnapZone {
    /// The zone's rectangle inside `area`. Halves and quarters tile exactly.
    pub fn rect(self, area: Rect) -> Rect {
        let hw = area.w / 2.0;
        let hh = area.h / 2.0;
        let mx = area.x + hw;
        let my = area.y + hh;
        match self {
            SnapZone::Left => Rect::new(area.x, area.y, hw, area.h),
            SnapZone::Right => Rect::new(mx, area.y, hw, area.h),
            SnapZone::TopLeft => Rect::new(area.x, area.y, hw, hh),
            SnapZone::TopRight => Rect::new(mx, area.y, hw, hh),
            SnapZone::BottomLeft => Rect::new(area.x, my, hw, hh),
            SnapZone::BottomRight => Rect::new(mx, my, hw, hh),
        }
    }
}

/// What dropping a dragged window at the pointer would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Maximize,
    Snap(SnapZone),
}

/// Pick a drop target from the pointer position. `edge` is how close to an
/// edge counts as "at" it; `corner` is how far along an edge corner zones
/// reach. A pointer beyond the area counts as at its edge.
pub fn drop_target_at(area: Rect, p: (f32, f32), edge: f32, corner: f32) -> Option<DropTarget> {
    let (x, y) = p;
    let at_left = x <= area.x + edge;
    let at_right = x >= area.right() - edge;
    let at_top = y <= area.y + edge;
    let at_bottom = y >= area.bottom() - edge;
    let near_left = x <= area.x + corner;
    let near_right = x >= area.right() - corner;
    let near_top = y <= area.y + corner;
    let near_bottom = y >= area.bottom() - corner;
    if at_left {
        return Some(DropTarget::Snap(if near_top {
            SnapZone::TopLeft
        } else if near_bottom {
            SnapZone::BottomLeft
        } else {
            SnapZone::Left
        }));
    }
    if at_right {
        return Some(DropTarget::Snap(if near_top {
            SnapZone::TopRight
        } else if near_bottom {
            SnapZone::BottomRight
        } else {
            SnapZone::Right
        }));
    }
    if at_top {
        return Some(if near_left {
            DropTarget::Snap(SnapZone::TopLeft)
        } else if near_right {
            DropTarget::Snap(SnapZone::TopRight)
        } else {
            DropTarget::Maximize
        });
    }
    if at_bottom {
        if near_left {
            return Some(DropTarget::Snap(SnapZone::BottomLeft));
        }
        if near_right {
            return Some(DropTarget::Snap(SnapZone::BottomRight));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0.0, 40.0, 1000.0, 600.0);

    #[test]
    fn halves_and_quarters_tile_the_area_exactly() {
        let area = |z: SnapZone| z.rect(AREA);
        let whole = AREA.w * AREA.h;
        let halves = area(SnapZone::Left).w * area(SnapZone::Left).h
            + area(SnapZone::Right).w * area(SnapZone::Right).h;
        assert_eq!(halves, whole);
        let quarters = [SnapZone::TopLeft, SnapZone::TopRight, SnapZone::BottomLeft, SnapZone::BottomRight]
            .iter()
            .map(|z| area(*z).w * area(*z).h)
            .sum::<f32>();
        assert_eq!(quarters, whole);
        assert_eq!(area(SnapZone::Left).right(), area(SnapZone::Right).x);
        assert_eq!(area(SnapZone::TopLeft).bottom(), area(SnapZone::BottomLeft).y);
    }

    fn at(x: f32, y: f32) -> Option<DropTarget> {
        drop_target_at(AREA, (x, y), 12.0, 96.0)
    }

    #[test]
    fn edges_select_halves_top_selects_maximize_corners_select_quarters() {
        assert_eq!(at(500.0, 41.0), Some(DropTarget::Maximize));
        assert_eq!(at(2.0, 340.0), Some(DropTarget::Snap(SnapZone::Left)));
        assert_eq!(at(998.0, 340.0), Some(DropTarget::Snap(SnapZone::Right)));
        assert_eq!(at(2.0, 45.0), Some(DropTarget::Snap(SnapZone::TopLeft)));
        assert_eq!(at(40.0, 41.0), Some(DropTarget::Snap(SnapZone::TopLeft)));
        assert_eq!(at(990.0, 45.0), Some(DropTarget::Snap(SnapZone::TopRight)));
        assert_eq!(at(2.0, 636.0), Some(DropTarget::Snap(SnapZone::BottomLeft)));
        assert_eq!(at(995.0, 636.0), Some(DropTarget::Snap(SnapZone::BottomRight)));
    }

    #[test]
    fn middle_and_bottom_edge_select_nothing() {
        assert_eq!(at(500.0, 300.0), None);
        assert_eq!(at(500.0, 638.0), None);
    }

    #[test]
    fn pointer_beyond_the_area_counts_as_at_the_edge() {
        assert_eq!(at(-50.0, 300.0), Some(DropTarget::Snap(SnapZone::Left)));
        assert_eq!(at(500.0, -10.0), Some(DropTarget::Maximize));
    }
}
