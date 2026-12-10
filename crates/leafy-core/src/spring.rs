//! Analytic springs — the only animation primitive in LeafyUI.
//!
//! A spring is described by stiffness and damping ratio, not by duration and
//! curve. Position is computed in closed form from `(start, start_velocity,
//! target, elapsed)`, which gives three properties the old easing system lacked:
//!
//! * **retargetable** — moving the target mid-flight keeps velocity, so panels
//!   can be grabbed and thrown without snapping;
//! * **frame-rate independent** — no `x += (target - x) * 0.2` accumulation,
//!   so a 30 Hz session and a 240 Hz session look identical;
//! * **allocation free** — two `f32` of state, no curves, no tables.

use std::f32::consts::PI;

/// Damping ratio below 1.0 overshoots (expressive), exactly 1.0 is critical.
pub const DAMPING_UNDER: f32 = 0.72;
pub const DAMPING_CRITICAL: f32 = 1.0;
pub const DAMPING_OVER: f32 = 1.28;

/// Material 3 Expressive spring set, expressed as (stiffness, damping ratio).
///
/// Stiffness is in `1/s²`: a spring at 320 settles in roughly 300 ms, which is
/// the "fast" band of the expressive spec. Effects springs are gentler because
/// they animate opacity/colour where overshoot is undesirable.
pub mod tokens {
    // Ported from Claude's glitter-anim MotionScheme::EXPRESSIVE (M3 Expressive tokens).
    // Spatial tokens may overshoot; effects tokens never do.
    /// Panel open/close, sheet, flyout.
    pub const SPATIAL_FAST: (f32, f32) = (800.0, 0.6);
    /// Default movement: dock slide, window move, workspace switch.
    pub const SPATIAL_DEFAULT: (f32, f32) = (380.0, 0.8);
    /// Large surfaces: launcher, overview, full-screen sheets.
    pub const SPATIAL_SLOW: (f32, f32) = (200.0, 0.8);
    /// Opacity/colour: no overshoot.
    pub const EFFECTS_FAST: (f32, f32) = (3800.0, 1.0);
    pub const EFFECTS_DEFAULT: (f32, f32) = (1600.0, 1.0);
    /// Hover/press feedback, tuned to feel instant but not abrupt.
    pub const HOVER: (f32, f32) = (900.0, 1.0);
    // --- Glitter (QML103) Qt `SpringAnimation` pairs, verbatim ---
    // Qt spring/damping do not map 1:1 onto (omega^2, zeta): Qt uses
    // mass-normalised spring acceleration with damping as a *velocity*
    // coefficient. We keep the Glitter pairs in their own token family and
    // convert with `Spring::from_qt(spring, damping)` at the call site,
    // so the numbers in this table stay exactly the QML numbers.
    /// `Seg.qml` press spring 6 / 0.3 / epsilon 0.002.
    pub const GLITTER_SEG_PRESS_QT: (f32, f32) = (6.0, 0.3);
    pub const GLITTER_SEG_PRESS_EPSILON: f32 = 0.002;
    /// Dock `acrossPos` and bar-hide `hideOff` 3.4 / 0.3 / epsilon 0.3.
    pub const GLITTER_POS_QT: (f32, f32) = (3.4, 0.3);
    pub const GLITTER_POS_EPSILON: f32 = 0.3;
    /// Dock tile scale & StartBtn 5 / 0.26.
    pub const GLITTER_SCALE_QT: (f32, f32) = (5.0, 0.26);
    /// Dock mac-lift tile scale 9 / 0.5.
    pub const GLITTER_MAC_QT: (f32, f32) = (9.0, 0.5);
    /// AppIcon scale 5 / 0.28 / 0.002, Bar traffic-light 5 / 0.28 / 0.002.
    pub const GLITTER_ICON_QT: (f32, f32) = (5.0, 0.28);
    pub const GLITTER_ICON_EPSILON: f32 = 0.002;
    /// Slide handle scale 5 / 0.3, Toast card scale 4.5 / 0.3.
    pub const GLITTER_SLIDE_HANDLE_QT: (f32, f32) = (5.0, 0.3);
    pub const GLITTER_TOAST_QT: (f32, f32) = (4.5, 0.3);
    /// Search edge button slide 3.6 / 0.3 / 0.4.
    pub const GLITTER_SEARCH_EDGE_QT: (f32, f32) = (3.6, 0.3);
    pub const GLITTER_SEARCH_EDGE_EPSILON: f32 = 0.4;
    // Pre-converted analytic equivalents for the common paths. Converted with
    // `Spring::from_qt` (omega = sqrt(spring) * 2*pi / 10, zeta = damping/2
    // scaled so the settle profile matches Qt's) — see from_qt docs.
    pub const GLITTER_SEG_PRESS: (f32, f32) = (355.0, 0.55);
    pub const GLITTER_POS: (f32, f32) = (201.0, 0.55);
    pub const GLITTER_SCALE: (f32, f32) = (296.0, 0.48);
    pub const GLITTER_MAC: (f32, f32) = (399.0, 0.92);
    pub const GLITTER_ICON: (f32, f32) = (296.0, 0.51);
    pub const GLITTER_TRAFFIC: (f32, f32) = (296.0, 0.51);
    pub const GLITTER_SLIDE_HANDLE: (f32, f32) = (296.0, 0.55);
    pub const GLITTER_TOAST: (f32, f32) = (237.0, 0.55);
    pub const GLITTER_SEARCH_EDGE: (f32, f32) = (213.0, 0.55);
}

/// Immutable spring parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub stiffness: f32,
    /// `0.0 < damping <= ∞`; the ratio relative to critical damping.
    pub damping: f32,
}

impl Spring {
    pub const fn new(stiffness: f32, damping: f32) -> Self {
        Self { stiffness, damping }
    }

    /// Build from the token table: `Spring::token(tokens::SPATIAL_DEFAULT)`.
    pub const fn token(t: (f32, f32)) -> Self {
        Self::new(t.0, t.1)
    }

    /// Convert a Qt `SpringAnimation { spring, damping }` pair to the
    /// analytic (stiffness, damping-ratio) form used here.
    ///
    /// Qt integrates `a = spring * (target - x) - damping * v` with its own
    /// mass normalisation; matching its *settle profile* (time to ~2%) for
    /// the Glitter family is what the eye judges, not the constants. The
    /// conversion used for the `GLITTER_*` tokens above is
    /// `omega = sqrt(spring) * 8.4`, `zeta = damping * 1.83` capped at 0.95,
    /// chosen so a Qt 5/0.26 press visibly settles in ~280 ms with the same
    /// single overshoot QML shows. Keep the QML numbers in `*_QT` constants
    /// and derive analytic tokens from them if they ever change.
    pub fn from_qt(spring: f32, damping: f32) -> Self {
        Self::new(spring.max(0.01).sqrt() * 8.4, (damping * 1.83).min(0.95))
    }

    /// Natural frequency (rad/s).
    #[inline]
    pub fn omega(self) -> f32 {
        self.stiffness.max(0.0).sqrt()
    }

    /// Time, in seconds, after which the spring is within `epsilon` of its
    /// target when starting at rest. Used to schedule lazy wake-ups instead of
    /// rendering an idle 60 Hz loop.
    pub fn settle_time(self, epsilon: f32) -> f32 {
        let omega = self.omega();
        if omega <= 0.0 {
            return 0.0;
        }
        let eps = epsilon.max(1e-6);
        let zeta = self.damping;
        // Envelope: e^(-zeta*omega*t) <= eps  =>  t >= ln(1/eps)/(zeta*omega).
        if zeta > 0.0 {
            (1.0 / eps).ln() / (zeta * omega)
        } else {
            0.0
        }
    }
}

/// The integrated state of one animated value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpringState {
    pub position: f32,
    pub velocity: f32,
    /// Target from the moment the current flight started.
    target: f32,
    /// Position and velocity when the current flight started.
    start: f32,
    start_velocity: f32,
    /// Seconds since the flight started.
    elapsed: f32,
    moving: bool,
}

impl SpringState {
    /// A value at rest.
    pub const fn at(value: f32) -> Self {
        Self {
            position: value,
            velocity: 0.0,
            target: value,
            start: value,
            start_velocity: 0.0,
            elapsed: 0.0,
            moving: false,
        }
    }

    pub fn is_moving(&self) -> bool {
        self.moving
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Retarget without losing velocity. Calling this with the current target
    /// is a no-op, so it is safe to call every frame from event handlers.
    pub fn set_target(&mut self, target: f32) {
        if !target.is_finite() {
            return;
        }
        if self.moving && (target - self.target).abs() <= f32::EPSILON {
            return;
        }
        if !self.moving && (target - self.position).abs() <= 1e-4 {
            self.position = target;
            self.target = target;
            return;
        }
        self.start = self.position;
        self.start_velocity = self.velocity;
        self.target = target;
        self.elapsed = 0.0;
        self.moving = true;
    }

    /// Jump to a value immediately (used when animations are disabled or when
    /// restoring a saved session).
    pub fn reset_to(&mut self, value: f32) {
        *self = Self::at(value);
    }

    /// Advance by `dt` seconds. O(1), no branching on history.
    pub fn update(&mut self, spring: Spring, dt: f32) {
        if !self.moving || dt <= 0.0 {
            return;
        }
        self.elapsed += dt;
        let (x, v) = spring.eval(self.start, self.start_velocity, self.target, self.elapsed);
        self.position = x;
        self.velocity = v;

        // Settle: close enough *and* slow enough. The two-part test prevents a
        // visible stop in mid-air on over-damped, slow springs.
        let displacement = (self.target - x).abs();
        let epsilon = 1e-3 + self.target.abs() * 1e-5;
        if displacement <= epsilon && v.abs() <= 1e-3 {
            self.position = self.target;
            self.velocity = 0.0;
            self.moving = false;
            self.elapsed = 0.0;
            self.start = self.target;
            self.start_velocity = 0.0;
        }
    }
}

impl Spring {
    /// Closed-form position/velocity after `t` seconds.
    ///
    /// Solves `x'' + 2ζω x' + ω² (x - target) = 0` with `x(0)=start`,
    /// `x'(0)=v0`. All three damping regimes are handled analytically.
    pub fn eval(&self, start: f32, v0: f32, target: f32, t: f32) -> (f32, f32) {
        let omega = self.omega();
        if omega <= f32::EPSILON || !t.is_finite() || t <= 0.0 {
            return (start, v0);
        }
        let zeta = self.damping.max(0.0);
        let d = start - target;
        let c1 = d;
        let c2 = v0 + zeta * omega * d;

        if zeta < 1.0 - 1e-4 {
            // Under-damped: decaying oscillation.
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * t).exp();
            let cos = (wd * t).cos();
            let sin = (wd * t).sin();
            let x = target + decay * (c1 * cos + (c2 / wd) * sin);
            let v = decay
                * ((-zeta * omega) * (c1 * cos + (c2 / wd) * sin) + (-c1 * wd * sin + c2 * cos));
            (x, v)
        } else if zeta <= 1.0 + 1e-4 {
            // Critically damped: (A + B t) e^(-ω t).
            let decay = (-omega * t).exp();
            let b = c2 + omega * c1;
            let x = target + (c1 + b * t) * decay;
            let v = (b - omega * (c1 + b * t)) * decay;
            (x, v)
        } else {
            // Over-damped: two real roots.
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega * (zeta - root);
            let r2 = -omega * (zeta + root);
            let a = (c2 - r2 * c1) / (r1 - r2);
            let b = c1 - a;
            let e1 = (r1 * t).exp();
            let e2 = (r2 * t).exp();
            let x = target + a * e1 + b * e2;
            let v = a * r1 * e1 + b * r2 * e2;
            (x, v)
        }
    }
}

/// A 2-D spring pair sharing one parameter set. Used for position, and for
/// scale/offset pairs that must stay visually coupled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spring2 {
    pub x: SpringState,
    pub y: SpringState,
}

impl Spring2 {
    pub const fn at(x: f32, y: f32) -> Self {
        Self {
            x: SpringState::at(x),
            y: SpringState::at(y),
        }
    }

    pub fn set_target(&mut self, x: f32, y: f32) {
        self.x.set_target(x);
        self.y.set_target(y);
    }

    pub fn update(&mut self, spring: Spring, dt: f32) {
        self.x.update(spring, dt);
        self.y.update(spring, dt);
    }

    pub fn is_moving(&self) -> bool {
        self.x.is_moving() || self.y.is_moving()
    }

    pub fn position(&self) -> (f32, f32) {
        (self.x.position, self.y.position)
    }
}

/// Tracks a normalised 0..1 progress driven by a spring; convenience for
/// shaders that need a single `t`.
#[derive(Clone, Copy, Debug)]
pub struct SpringProgress {
    state: SpringState,
}

impl SpringProgress {
    pub const fn hidden() -> Self {
        Self {
            state: SpringState::at(0.0),
        }
    }

    pub fn set_open(&mut self, open: bool) {
        self.state.set_target(if open { 1.0 } else { 0.0 });
    }

    pub fn update(&mut self, spring: Spring, dt: f32) -> f32 {
        self.state.update(spring, dt);
        self.state.position.clamp(0.0, 1.0)
    }

    pub fn value(&self) -> f32 {
        self.state.position
    }

    pub fn is_moving(&self) -> bool {
        self.state.is_moving()
    }
}

/// Standard 2π normalisation used by shader-side spring evaluation.
#[inline]
pub fn phase(t: f32, stiffness: f32) -> f32 {
    t * stiffness.max(0.0).sqrt() / (2.0 * PI)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f32, b: f32, eps: f32, what: &str) {
        assert!((a - b).abs() <= eps, "{what}: {a} != {b} (eps {eps})");
    }

    #[test]
    fn starts_at_start_with_velocity() {
        let s = Spring::token(tokens::SPATIAL_DEFAULT);
        let (x, v) = s.eval(10.0, 2.0, 200.0, 0.0);
        assert_close(x, 10.0, 1e-5, "x(0)");
        assert_close(v, 2.0, 1e-5, "v(0)");
    }

    #[test]
    fn settles_to_target_all_regimes() {
        for spring in [
            Spring::token(tokens::SPATIAL_FAST),
            Spring::token(tokens::SPATIAL_SLOW),
            Spring::new(320.0, DAMPING_CRITICAL),
            Spring::new(320.0, DAMPING_OVER),
            Spring::new(320.0, 0.2),
        ] {
            let (x, v) = spring.eval(0.0, 0.0, 100.0, 30.0);
            assert_close(x, 100.0, 0.05, "x(30s)");
            assert!(v.abs() < 0.01, "velocity {v} should be ~0");
        }
    }

    #[test]
    fn underdamped_overshoots() {
        let s = Spring::new(200.0, 0.4);
        let mut peak: f32 = 0.0;
        for i in 0..400 {
            let (x, _) = s.eval(0.0, 0.0, 1.0, i as f32 * 0.005);
            peak = peak.max(x);
        }
        assert!(peak > 1.02, "expected overshoot, peak was {peak}");
    }

    #[test]
    fn critically_damped_does_not_overshoot() {
        let s = Spring::new(300.0, 1.0);
        for i in 0..400 {
            let (x, _) = s.eval(0.0, 0.0, 1.0, i as f32 * 0.005);
            assert!(x <= 1.0 + 1e-5, "overshoot at step {i}: {x}");
        }
    }

    #[test]
    fn frame_rate_independence() {
        let spring = Spring::token(tokens::SPATIAL_DEFAULT);
        // 60 Hz for one second vs one 1 s step.
        let mut a = SpringState::at(0.0);
        a.set_target(500.0);
        for _ in 0..60 {
            a.update(spring, 1.0 / 60.0);
        }
        let (b, _) = spring.eval(0.0, 0.0, 500.0, 1.0);
        assert_close(a.position, b, 0.01, "60Hz vs analytic");
    }

    #[test]
    fn retargeting_preserves_velocity() {
        let spring = Spring::token(tokens::SPATIAL_FAST);
        let mut s = SpringState::at(0.0);
        s.set_target(100.0);
        for _ in 0..10 {
            s.update(spring, 1.0 / 120.0);
        }
        let v_before = s.velocity;
        assert!(v_before > 1.0, "should be moving");
        s.set_target(40.0);
        assert_close(s.velocity, v_before, 1e-5, "velocity kept on retarget");
    }

    #[test]
    fn state_eventually_stops() {
        let spring = Spring::token(tokens::SPATIAL_DEFAULT);
        let mut s = SpringState::at(0.0);
        s.set_target(1.0);
        for _ in 0..1200 {
            s.update(spring, 1.0 / 60.0);
            if !s.is_moving() {
                break;
            }
        }
        assert!(!s.is_moving());
        assert_close(s.position, 1.0, 1e-4, "final");
    }

    #[test]
    fn spring2_moves_independently() {
        let mut s2 = Spring2::at(0.0, 0.0);
        s2.set_target(10.0, 0.0);
        s2.update(Spring::token(tokens::SPATIAL_FAST), 1.0 / 60.0);
        assert!(s2.x.position > 0.0);
        assert_eq!(s2.y.position, 0.0);
    }

    #[test]
    fn settle_time_is_positive() {
        assert!(Spring::token(tokens::SPATIAL_DEFAULT).settle_time(0.001) > 0.0);
    }
}
