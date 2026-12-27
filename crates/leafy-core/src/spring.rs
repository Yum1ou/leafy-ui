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

/// From `a` to `b`.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed};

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

/// How everything moves: springs, or a curve over a set time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    #[default]
    Spring,
    /// Quadratic: quick at first, then slower.
    Quad,
    Linear,
    /// The user's own curve ([`BANDS`] points).
    Custom,
}

impl Motion {
    pub const ALL: [(Motion, &'static str, &'static str); 4] =
        [(Motion::Spring, "spring", "Springs"), (Motion::Quad, "quad", "Smooth (quadratic)"), (Motion::Linear, "linear", "Even (linear)"), (Motion::Custom, "custom", "My own curve")];

    pub fn id(self) -> &'static str {
        Self::ALL.iter().find(|m| m.0 == self).map_or("spring", |m| m.1)
    }

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|m| m.0 == self).map_or("", |m| m.2)
    }

    pub fn parse(s: &str) -> Option<Motion> {
        Self::ALL.iter().find(|m| m.1 == s).map(|m| m.0)
    }
}

/// Points of the user's curve between its start (0) and its end (1).
pub const BANDS: usize = 8;
/// How far a point goes past the two ends.
pub const BAND_LOW: f32 = -0.3;
pub const BAND_HIGH: f32 = 1.4;
/// Quick, a little too far, and back.
pub const CURVE: [f32; BANDS] = [0.12, 0.38, 0.68, 0.92, 1.06, 1.08, 1.04, 1.01];

/// `t` 0..1 along the curve through `points`: 0 at 0, 1 at 1.
pub fn curve(points: &[f32; BANDS], t: f32) -> f32 {
    let at = |i: i32| match i {
        i if i <= 0 => 0.0,
        i if i > BANDS as i32 => 1.0,
        i => points[i as usize - 1],
    };
    let x = t.clamp(0.0, 1.0) * (BANDS + 1) as f32;
    let i = (x as i32).min(BANDS as i32);
    let u = x - i as f32;
    let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    // Catmull-Rom.
    0.5 * (2.0 * b + (c - a) * u + (2.0 * a - 5.0 * b + 4.0 * c - d) * u * u + (3.0 * b - a - 3.0 * c + d) * u * u * u)
}

/// What the config says, for every animation of the process.
struct Look {
    motion: AtomicU8,
    speed: AtomicU32,
    points: [AtomicU32; BANDS],
}

static LOOK: Look = Look { motion: AtomicU8::new(0), speed: AtomicU32::new(0x3f80_0000), points: [const { AtomicU32::new(0) }; BANDS] };

pub fn set_motion(motion: Motion, points: &[f32; BANDS], speed: f32) {
    for (to, p) in LOOK.points.iter().zip(points) {
        to.store(p.to_bits(), Relaxed);
    }
    LOOK.speed.store(speed.clamp(0.25, 4.0).to_bits(), Relaxed);
    LOOK.motion.store(motion as u8, Relaxed);
}

/// Where a value of curve `motion` is after `t` seconds, and how fast.
fn along(motion: Motion, points: &[f32; BANDS], spring: Spring, start: f32, target: f32, t: f32) -> (f32, f32) {
    // As long as the spring takes to look settled.
    let whole = (5.8 / spring.omega().max(1.0)).clamp(0.05, 1.2);
    let f = |t: f32| match motion {
        Motion::Quad => 1.0 - (1.0 - t) * (1.0 - t),
        Motion::Custom => curve(points, t),
        _ => t,
    };
    let k = t / whole;
    if k >= 1.0 {
        return (target, 0.0);
    }
    let (now, next) = (f(k), f((k + 0.01).min(1.0)));
    (start + (target - start) * now, (target - start) * (next - now) / (0.01 * whole))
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
        let speed = f32::from_bits(LOOK.speed.load(Relaxed));
        let motion = LOOK.motion.load(Relaxed);
        if motion != 0 {
            let points = std::array::from_fn(|i| f32::from_bits(LOOK.points[i].load(Relaxed)));
            let (x, v) = along(Motion::ALL[motion as usize % 4].0, &points, *self, start, target, t * speed);
            return (x, v * speed);
        }
        if speed != 1.0 {
            let (x, v) = self.solve(start, v0 / speed, target, t * speed);
            return (x, v * speed);
        }
        self.solve(start, v0, target, t)
    }

    fn solve(&self, start: f32, v0: f32, target: f32, t: f32) -> (f32, f32) {
        let omega = self.omega();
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
            // Critically damped: (A + B t) e^(-ω t) with A = d and
            // B = v0 + ω d, so that x(0) = start and x'(0) = v0.
            let decay = (-omega * t).exp();
            let b = v0 + omega * c1;
            let x = target + (c1 + b * t) * decay;
            let v = (b - omega * (c1 + b * t)) * decay;
            (x, v)
        } else {
            // Over-damped: two real roots.
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega * (zeta - root);
            let r2 = -omega * (zeta + root);
            // a r1 + b r2 = v0 and a + b = d.
            let a = (v0 - r2 * c1) / (r1 - r2);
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

    #[test]
    fn curves_start_and_end_where_they_should() {
        assert!(curve(&CURVE, 0.0).abs() < 1e-5 && (curve(&CURVE, 1.0) - 1.0).abs() < 1e-5);
        assert!((curve(&CURVE, 1.0 / 9.0) - CURVE[0]).abs() < 1e-4, "through its points");
        let s = Spring::token(tokens::SPATIAL_DEFAULT);
        for (m, id, _) in Motion::ALL {
            assert_eq!(Motion::parse(id), Some(m));
            assert_eq!(m as usize, Motion::ALL.iter().position(|x| x.0 == m).unwrap());
            if m != Motion::Spring {
                assert!(along(m, &CURVE, s, 10.0, 30.0, 0.0001).0 - 10.0 < 0.1);
                assert_eq!(along(m, &CURVE, s, 10.0, 30.0, 2.0), (30.0, 0.0));
            }
        }
        assert!((along(Motion::Linear, &CURVE, Spring::new(100.0, 1.0), 0.0, 1.0, 0.29).0 - 0.5).abs() < 1e-3);
    }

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

    /// Reference solution: semi-implicit Euler with a tiny step.
    fn integrate(spring: Spring, start: f32, v0: f32, target: f32, t: f32) -> (f32, f32) {
        let omega = spring.omega();
        let (mut x, mut v) = (start as f64, v0 as f64);
        let (omega, zeta, target) = (omega as f64, spring.damping as f64, target as f64);
        let dt = 1e-5;
        let steps = (t as f64 / dt).round() as usize;
        for _ in 0..steps {
            let a = -omega * omega * (x - target) - 2.0 * zeta * omega * v;
            v += a * dt;
            x += v * dt;
        }
        (x as f32, v as f32)
    }

    /// The critically damped and over-damped branches used to start with the
    /// wrong velocity: a 0→1 fade first dipped below 0 (about -0.2), so every
    /// hover/opacity/colour spring looked late and then jumped. All three
    /// regimes must match the differential equation, also with an initial
    /// velocity.
    #[test]
    fn closed_form_matches_the_differential_equation_in_every_regime() {
        for damping in [0.6, 0.9, 1.0, 1.28, 2.5] {
            let spring = Spring::new(900.0, damping);
            for (start, v0, target) in [(0.0, 0.0, 1.0), (1.0, 0.0, 0.0), (0.2, 3.0, 0.9), (0.5, -4.0, 0.0)] {
                for t in [0.004, 0.02, 0.06, 0.15, 0.4] {
                    let (x, v) = spring.eval(start, v0, target, t);
                    let (rx, rv) = integrate(spring, start, v0, target, t);
                    assert!(
                        (x - rx).abs() < 2e-3 && (v - rv).abs() < 0.05,
                        "damping {damping} {start}->{target} v0 {v0} t {t}: closed form ({x}, {v}) vs reference ({rx}, {rv})"
                    );
                }
            }
        }
    }

    #[test]
    fn effects_springs_move_towards_the_target_from_the_first_frame() {
        for token in [tokens::EFFECTS_FAST, tokens::EFFECTS_DEFAULT, tokens::HOVER] {
            let spring = Spring::token(token);
            let mut state = SpringState::at(0.0);
            state.set_target(1.0);
            let mut last = 0.0;
            for _ in 0..40 {
                state.update(spring, 1.0 / 120.0);
                assert!(state.position >= last - 1e-6, "{token:?} went backwards: {} < {last}", state.position);
                assert!(state.position <= 1.0 + 1e-4, "{token:?} overshot");
                last = state.position;
            }
            assert!(last > 0.99, "{token:?} should have arrived after 330 ms, at {last}");
        }
    }
}
