//! Glitter `Pop.qml` motion for every small popup card (clock, power, …).
//!
//! Opening: opacity 220 ms OutCubic, scale 0.96 → 1 in 300 ms OutQuint, a
//! 10 px slide in 320 ms OutQuint. Closing: 200 ms, scale and slide InCubic.
//! The card stays painted until the closing fade ends. Time comes from the
//! shell's `tick` (`dt`), never from the wall clock, so tests stay exact.

use leafy_render::Scene;

pub fn out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn out_quint(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(5)
}

pub fn in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

/// Qt `Easing.OutBack` (overshoot 1.70158).
pub fn out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    let s = 1.70158;
    t * t * ((s + 1.0) * t + s) + 1.0
}

/// Glitter `Pop.fromScale`.
pub const FROM_SCALE: f32 = 0.96;
/// Glitter `Pop.slide` in logical pixels.
pub const SLIDE: f32 = 10.0;

/// How a popup is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopState {
    pub alpha: f32,
    pub scale: f32,
    /// 0 = in place, 1 = moved by the whole slide distance.
    pub offset: f32,
}

impl PopState {
    pub const SHOWN: PopState = PopState { alpha: 1.0, scale: 1.0, offset: 0.0 };
    pub const HIDDEN: PopState = PopState { alpha: 0.0, scale: FROM_SCALE, offset: 1.0 };

    pub fn at_rest(self) -> bool {
        self == PopState::SHOWN
    }
}

/// The popups that hang off a bar element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pop {
    ControlCenter,
    Calendar,
    Power,
    Media,
    Tray,
    Start,
    Clips,
    Search,
}

impl Pop {
    pub const COUNT: usize = Pop::Search as usize + 1;
}

/// The bar element a popup opens from: its rect, its bar's and the edge
/// that bar is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub chip: leafy_core::layout::Rect,
    pub bar: leafy_core::layout::Rect,
    pub edge: leafy_core::layout::Edge,
}

thread_local! {
    /// Set by the shell with every paint; layouts read it, so a popup is
    /// drawn, hovered and clicked at the same place.
    static ANCHORS: std::cell::Cell<[Option<Anchor>; Pop::COUNT]> = const { std::cell::Cell::new([None; Pop::COUNT]) };
}

pub fn set_anchor(pop: Pop, anchor: Option<Anchor>) {
    let mut all = ANCHORS.get();
    all[pop as usize] = anchor;
    ANCHORS.set(all);
}

pub fn anchor(pop: Pop) -> Option<Anchor> {
    ANCHORS.get()[pop as usize]
}

/// Where a popup that would sit at `rest` (Glitter's place, under a top bar)
/// goes: right by the bar its element is on, whatever edge that is. Along a
/// top or bottom bar it keeps its place while the element is within it.
pub fn place(pop: Pop, rest: leafy_core::layout::Rect, screen: leafy_core::layout::Rect, scale: f32) -> leafy_core::layout::Rect {
    use leafy_core::layout::{Edge, Rect};
    let Some(a) = anchor(pop) else { return rest };
    let (away, side) = (9.0 * scale, 12.0 * scale);
    let within = |v: f32, lo: f32, hi: f32| v.min(hi).max(lo);
    let (cx, cy) = (a.chip.x + a.chip.w * 0.5, a.chip.y + a.chip.h * 0.5);
    let along_x = if cx >= rest.x && cx <= rest.right() { rest.x } else { within(cx - rest.w * 0.5, screen.x + side, screen.right() - side - rest.w) };
    let along_y = within(cy - rest.h * 0.5, screen.y + side, screen.bottom() - side - rest.h);
    match a.edge {
        Edge::Top => Rect::new(along_x, a.bar.bottom() + away, rest.w, rest.h),
        Edge::Bottom => Rect::new(along_x, (a.bar.y - away - rest.h).max(screen.y + side), rest.w, rest.h),
        Edge::Left => Rect::new(a.bar.right() + away, along_y, rest.w, rest.h),
        Edge::Right => Rect::new(a.bar.x - away - rest.w, along_y, rest.w, rest.h),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PopFx {
    open: bool,
    /// Seconds since the last open/close.
    t: f32,
    /// Where the card was when it last changed direction.
    from: PopState,
    /// The bar element it grows out of (`morph::emerge`), when the shell
    /// knows it; the card then skips Glitter's fade-and-slide.
    pub emerge_from: Option<leafy_core::layout::Rect>,
    /// Emerge progress when it last changed direction.
    p_from: f32,
}

impl Default for PopFx {
    fn default() -> Self {
        PopFx { open: false, t: 10.0, from: PopState::HIDDEN, emerge_from: None, p_from: 0.0 }
    }
}

impl PopFx {
    /// Follow the panel's `open` flag (call once per tick, before `advance`).
    pub fn sync(&mut self, open: bool, animate: bool) {
        if open != self.open {
            self.from = self.state();
            self.p_from = self.emerge_progress();
            self.open = open;
            self.t = 0.0;
        }
        if !animate {
            self.t = 10.0;
        }
    }

    /// The open flag as last synced.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Advance by `dt` seconds; true while still moving.
    pub fn advance(&mut self, dt: f32) -> bool {
        let moving = self.is_moving();
        if moving {
            self.t += dt.max(0.0);
        }
        moving
    }

    pub fn is_moving(&self) -> bool {
        if self.emerge_from.is_some() {
            return self.t < if self.open { 0.65 } else { 0.4 };
        }
        self.t < if self.open { 0.32 } else { 0.20 }
    }

    /// 0 = in the bar element, 1 = open (spring, `morph::spring_progress`).
    pub fn emerge_progress(&self) -> f32 {
        if self.t >= 10.0 {
            return if self.open { 1.0 } else { 0.0 };
        }
        crate::morph::spring_progress(self.open, self.p_from, self.t)
    }

    /// Whether anything of the card is on screen (still closing counts).
    pub fn visible(&self) -> bool {
        self.open || self.is_moving()
    }

    pub fn state(&self) -> PopState {
        let (to, a, s, o) = if self.open {
            (PopState::SHOWN, out_cubic(self.t / 0.22), out_quint(self.t / 0.30), out_quint(self.t / 0.32))
        } else {
            (PopState::HIDDEN, out_cubic(self.t / 0.20), in_cubic(self.t / 0.20), in_cubic(self.t / 0.20))
        };
        let f = self.from;
        PopState {
            alpha: f.alpha + (to.alpha - f.alpha) * a,
            scale: f.scale + (to.scale - f.scale) * s,
            offset: f.offset + (to.offset - f.offset) * o,
        }
    }

    /// The state to draw for a panel whose flag is `open`. A flag flipped
    /// since the last tick (tests, or a paint before the first tick) shows
    /// the end state instead of a stale frame.
    pub fn frame(&self, open: bool) -> PopState {
        if self.emerge_from.is_some() {
            // The shell moves the card out of its bar element instead.
            return if open || self.is_moving() { PopState::SHOWN } else { PopState::HIDDEN };
        }
        if open != self.open {
            return if open { PopState::SHOWN } else { PopState::HIDDEN };
        }
        self.state()
    }

    /// Fade, grow and slide everything painted since `start`. `origin` is
    /// the point the card grows from; `slide` the signed slide distance in
    /// pixels (negative = comes down from above).
    pub fn apply(state: PopState, scene: &mut Scene, start: usize, origin: (f32, f32), slide: f32) {
        if state.at_rest() {
            return;
        }
        scene.transform_from(start, origin, state.scale, 0.0, slide * state.offset);
        scene.fade_from(start, state.alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fx: &mut PopFx, open: bool, secs: f32) -> Vec<PopState> {
        fx.sync(open, true);
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < secs {
            fx.advance(1.0 / 120.0);
            out.push(fx.state());
            t += 1.0 / 120.0;
        }
        out
    }

    #[test]
    fn opening_fades_grows_and_lands_in_glitter_time() {
        let mut fx = PopFx::default();
        assert_eq!(fx.state(), PopState::HIDDEN);
        let frames = run(&mut fx, true, 0.4);
        assert!(frames.windows(2).all(|w| w[1].alpha >= w[0].alpha && w[1].scale >= w[0].scale));
        assert!(!fx.is_moving());
        assert!(fx.state().at_rest());
        // Half way through, it is already mostly visible (decelerating curves).
        let mid = frames[18];
        assert!(mid.alpha > 0.7 && mid.scale > 0.98, "{mid:?}");
    }

    #[test]
    fn closing_mid_opening_starts_from_where_the_card_is() {
        let mut fx = PopFx::default();
        run(&mut fx, true, 0.05);
        let at = fx.state();
        fx.sync(false, true);
        assert_eq!(fx.state(), at, "no jump when the direction flips");
        run(&mut fx, false, 0.25);
        assert_eq!(fx.state(), PopState::HIDDEN);
    }

    #[test]
    fn without_animations_it_snaps() {
        let mut fx = PopFx::default();
        fx.sync(true, false);
        assert!(fx.state().at_rest() && !fx.is_moving());
    }

    #[test]
    fn easing_curves_hit_their_ends() {
        for f in [out_cubic, out_quint, in_cubic, out_back] {
            assert!(f(0.0).abs() < 1e-6 && (f(1.0) - 1.0).abs() < 1e-6);
        }
        assert!(out_back(0.7) > 1.0, "OutBack overshoots");
    }
}
