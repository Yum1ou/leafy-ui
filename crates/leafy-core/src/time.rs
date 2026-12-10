//! Nanosecond clock helpers. Wall time is not used for animation or scheduling:
//! everything is monotonic, so suspend/resume and NTP jumps cannot make springs
//! explode or panels unload early.

use std::time::Instant;

/// Milliseconds since `base`, as `f32` — convenient for shaders and springs.
#[inline]
pub fn ms_since(base: Instant, now: Instant) -> f32 {
    now.saturating_duration_since(base).as_secs_f32() * 1000.0
}

/// Convert a duration to milliseconds without pinning the caller to `f32`.
#[inline]
pub fn to_ms(d: std::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// A cheap frame clock: converts the delta between frames into a clamped `dt`,
/// so a 3-second stall (debugger, suspend) never integrates into one giant step.
pub struct FrameClock {
    last: Instant,
}

impl FrameClock {
    pub fn new() -> Self {
        Self {
            last: Instant::now(),
        }
    }

    pub fn reset(&mut self, now: Instant) {
        self.last = now;
    }

    /// Seconds since the previous call, clamped to `[0, 0.1]`.
    #[inline]
    pub fn tick(&mut self, now: Instant) -> f32 {
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        self.last = now;
        dt.clamp(0.0, 0.1)
    }
}

impl Default for FrameClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn clock_clamps_long_stalls() {
        let mut c = FrameClock::new();
        c.reset(Instant::now() - Duration::from_secs(5));
        let dt = c.tick(Instant::now());
        assert!(dt <= 0.1 + f32::EPSILON, "dt was {dt}");
        assert!(dt >= 0.0);
    }
}
