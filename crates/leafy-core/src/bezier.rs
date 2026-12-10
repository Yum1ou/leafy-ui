//! Cubic-bezier easing curves — the Glitter `Theme.ease*` family.
//!
//! Glitter (QML103) drives its non-spring animations with three explicit
//! cubic beziers (`Theme.qml:88-90`):
//!
//! - `easeDecel [0.05, 0.7, 0.1, 1.0]` — entrance, fast start, soft arrival;
//! - `easeAccel [0.3, 0.0, 0.8, 0.15]` — exit, slow start, fast vanish;
//! - `easeStd   [0.2, 0.0, 0.0, 1.0]` — state changes (colour, size).
//!
//! And the three Glitter durations (`durFast/durBase/durSlow = 120/240/400`,
//! `Theme.qml:91-93`). Evaluation is the standard Newton/bisection inversion
//! of `x(t)` (CSS cubic-bezier semantics), allocation-free and O(1) for the
//! well-conditioned control points Glitter uses.

/// A cubic bezier with fixed endpoints (0,0) and (1,1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    /// Glitter `Theme.easeDecel` (`Theme.qml:88`).
    pub const DECEL: CubicBezier = CubicBezier::new(0.05, 0.7, 0.1, 1.0);
    /// Glitter `Theme.easeAccel` (`Theme.qml:89`).
    pub const ACCEL: CubicBezier = CubicBezier::new(0.3, 0.0, 0.8, 0.15);
    /// Glitter `Theme.easeStd` (`Theme.qml:90`).
    pub const STD: CubicBezier = CubicBezier::new(0.2, 0.0, 0.0, 1.0);
    /// Linear.
    pub const LINEAR: CubicBezier = CubicBezier::new(0.0, 0.0, 1.0, 1.0);

    fn curve_x(&self, t: f32) -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * self.x1 + 3.0 * u * t * t * self.x2 + t * t * t
    }

    fn curve_y(&self, t: f32) -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * t * self.y1 + 3.0 * u * t * t * self.y2 + t * t * t
    }

    fn curve_dx(&self, t: f32) -> f32 {
        let u = 1.0 - t;
        3.0 * u * u * self.x1 + 6.0 * u * t * (self.x2 - self.x1) + 3.0 * t * t * (1.0 - self.x2)
    }

    /// Eased output for normalised input `x` in 0..1 (clamped outside).
    pub fn eval(&self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        // Invert x(t) with Newton iterations, falling back to bisection.
        // Glitter's curves are monotonic in x, so this converges in <5 steps.
        let mut t = x;
        for _ in 0..8 {
            let err = self.curve_x(t) - x;
            if err.abs() < 1e-6 {
                break;
            }
            let d = self.curve_dx(t);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - err / d).clamp(0.0, 1.0);
        }
        if (self.curve_x(t) - x).abs() > 1e-4 {
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..32 {
                t = 0.5 * (lo + hi);
                if self.curve_x(t) < x {
                    lo = t;
                } else {
                    hi = t;
                }
            }
        }
        self.curve_y(t)
    }
}

impl Default for CubicBezier {
    fn default() -> Self {
        Self::STD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_fixed() {
        for c in [CubicBezier::DECEL, CubicBezier::ACCEL, CubicBezier::STD, CubicBezier::LINEAR] {
            assert_eq!(c.eval(0.0), 0.0);
            assert_eq!(c.eval(1.0), 1.0);
            assert_eq!(c.eval(-1.0), 0.0);
            assert_eq!(c.eval(2.0), 1.0);
        }
    }

    #[test]
    fn decel_is_fast_early() {
        // easeDecel covers most of the distance in the first half.
        assert!(CubicBezier::DECEL.eval(0.25) > 0.55, "decel(0.25)={}", CubicBezier::DECEL.eval(0.25));
        assert!(CubicBezier::DECEL.eval(0.5) > 0.8);
    }

    #[test]
    fn accel_is_slow_early() {
        assert!(CubicBezier::ACCEL.eval(0.5) < 0.45, "accel(0.5)={}", CubicBezier::ACCEL.eval(0.5));
    }

    #[test]
    fn std_is_between() {
        let v = CubicBezier::STD.eval(0.5);
        assert!(v > 0.4 && v < 0.95, "std(0.5)={v}");
    }

    #[test]
    fn monotonic_and_linear_identity() {
        let mut prev = 0.0;
        for i in 1..=20 {
            let x = i as f32 / 20.0;
            let y = CubicBezier::STD.eval(x);
            assert!(y >= prev - 1e-5, "non-monotonic at {x}");
            prev = y;
            assert!((CubicBezier::LINEAR.eval(x) - x).abs() < 1e-4);
        }
    }
}
