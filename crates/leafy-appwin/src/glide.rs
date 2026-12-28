//! Smooth scrolling for every window: a wheel notch sets off gently and lands
//! gently (a spring that does not swing), notch after notch in one movement, and content a finger, a pen or a touchpad lets go of keeps moving
//! and slows down. Amounts are wheel notches; apps get them in small steps
//! and follow each one exactly (48 logical px a notch).

use std::time::{Duration, Instant};

/// How far one wheel notch goes, in the 48 px units above.
pub const WHEEL: f32 = 2.0;
/// The spring a wheel's distance is covered by: higher arrives sooner.
const WHEEL_SPRING: f32 = 22.0;
/// How fast a let go content slows down (e-folds a second), like Android.
const FLING_DECAY: f32 = 3.2;
/// Slower than this (notches a second) it does not fling, or stops.
const FLING_MIN: f32 = 0.6;
const FLING_START: f32 = 2.5;
const FLING_MAX: f32 = 150.0;
/// Movement this old says nothing about the speed at the end.
const WINDOW: Duration = Duration::from_millis(90);

#[derive(Default)]
pub struct Glide {
    /// Where the pointer or the finger was: the content there moves.
    pub at: (f32, f32),
    /// What the wheel still has to go, and how fast it goes now.
    left: (f32, f32),
    roll: (f32, f32),
    speed: (f32, f32),
    /// The last movements of the finger.
    trail: Vec<(Instant, f32, f32)>,
}

impl Glide {
    pub fn moving(&self) -> bool {
        self.left != (0.0, 0.0) || self.speed != (0.0, 0.0)
    }

    pub fn stop(&mut self) {
        self.left = (0.0, 0.0);
        self.roll = (0.0, 0.0);
        self.speed = (0.0, 0.0);
        self.trail.clear();
    }

    /// The wheel turned; turning it back drops what was left the other way.
    pub fn wheel(&mut self, at: (f32, f32), dx: f32, dy: f32) {
        self.speed = (0.0, 0.0);
        self.at = at;
        let add = |left: &mut f32, roll: &mut f32, d: f32| {
            if *left * d < 0.0 {
                (*left, *roll) = (d, 0.0);
            } else {
                *left += d;
            }
        };
        add(&mut self.left.0, &mut self.roll.0, dx);
        add(&mut self.left.1, &mut self.roll.1, dy);
    }

    /// The finger moved the content by this much (already applied).
    pub fn follow(&mut self, at: (f32, f32), dx: f32, dy: f32, now: Instant) {
        self.left = (0.0, 0.0);
        self.roll = (0.0, 0.0);
        self.speed = (0.0, 0.0);
        self.at = at;
        self.trail.retain(|m| now.duration_since(m.0) < WINDOW);
        self.trail.push((now, dx, dy));
    }

    /// The finger lifted: go on at its speed.
    pub fn let_go(&mut self, now: Instant) {
        let trail = std::mem::take(&mut self.trail);
        let trail: Vec<_> = trail.into_iter().filter(|m| now.duration_since(m.0) < WINDOW).collect();
        let Some(first) = trail.first() else { return };
        // The first movement ended when the measured time began.
        let t = now.duration_since(first.0).as_secs_f32().max(0.012);
        let sum = trail[1..].iter().fold((0.0, 0.0), |s, m| (s.0 + m.1, s.1 + m.2));
        let v = |d: f32| if (d / t).abs() < FLING_START { 0.0 } else { (d / t).clamp(-FLING_MAX, FLING_MAX) };
        self.speed = (v(sum.0), v(sum.1));
    }

    /// The movement of a frame `dt` long.
    pub fn step(&mut self, dt: f32) -> (f32, f32) {
        // The spring worked out exactly for `dt`, however long the frame was.
        let (w, e) = (WHEEL_SPRING, (-dt * WHEEL_SPRING).exp());
        let wheel = |left: &mut f32, roll: &mut f32| {
            let b = *left * w - *roll;
            let now = (*left + b * dt) * e;
            let v = (*roll + b * w * dt) * e;
            let done = now.abs() < 0.012 && v.abs() < 0.4;
            let d = if done { *left } else { *left - now };
            (*left, *roll) = if done { (0.0, 0.0) } else { (now, v) };
            d
        };
        let slow = (-dt * FLING_DECAY).exp();
        let fling = |v: &mut f32| {
            let d = *v * (1.0 - slow) / FLING_DECAY;
            *v = if v.abs() < FLING_MIN { 0.0 } else { *v * slow };
            d
        };
        (wheel(&mut self.left.0, &mut self.roll.0) + fling(&mut self.speed.0), wheel(&mut self.left.1, &mut self.roll.1) + fling(&mut self.speed.1))
    }
}

impl Glide {
    /// How fast it is still going, notches a second down.
    pub fn speed_y(&self) -> f32 {
        self.speed.1 + self.roll.1
    }
}

/// Android's stretch at the end of a list: the content is drawn out from the
/// edge it was pulled at, and springs back.
#[derive(Default)]
pub struct Stretch {
    /// The part of the window that last scrolled.
    region: Option<[i32; 4]>,
    /// How far, -1 (pulled at the top) to 1 (at the bottom).
    pull: f32,
    vel: f32,
    /// The finger's way past the end, px.
    over: f32,
}

/// The most the content is drawn out.
const STRETCH: f32 = 0.09;

impl Stretch {
    pub fn moving(&self) -> bool {
        self.pull != 0.0 || self.vel != 0.0
    }

    /// The stretched part and by how much (negative: at the top).
    pub fn shown(&self) -> Option<([i32; 4], f32)> {
        let k = self.pull.clamp(-1.0, 1.0) * STRETCH;
        self.region.filter(|_| k.abs() > 2e-4).map(|r| (r, k))
    }

    /// The window at `at` was asked to scroll by `d` notches and `boxes`
    /// changed. `held`: a finger pulls, px a notch. `true`: the end stopped
    /// it, nothing goes on by itself.
    pub fn fed(&mut self, at: (f32, f32), d: f32, boxes: &[[i32; 4]], held: Option<f32>, speed: f32, size: (i32, i32)) -> bool {
        let inside = |r: &[i32; 4]| at.0 >= r[0] as f32 && at.0 < r[2] as f32 && at.1 >= r[1] as f32 && at.1 < r[3] as f32;
        if let Some(b) = boxes.iter().find(|b| inside(b)) {
            // It scrolled. (A small change is a button, not a list.)
            if (b[3] - b[1]) * 4 > size.1 && (b[2] - b[0]) * 6 > size.0 {
                self.region = Some(*b);
                self.over = 0.0;
            }
            return false;
        }
        let Some(r) = self.region.filter(inside) else { return false };
        if let Some(px) = held {
            self.over += d * px;
            let h = ((r[3] - r[1]) as f32 * 0.6).max(1.0);
            self.pull = self.over.signum() * (1.0 - (-self.over.abs() / h).exp());
            self.vel = 0.0;
            return false;
        }
        // What was left of the speed goes into the stretch.
        self.vel += (speed.signum() * (speed.abs() * 0.16).min(9.0)).clamp(-9.0, 9.0);
        true
    }

    pub fn tick(&mut self, dt: f32, held: bool) {
        if held && self.over != 0.0 {
            return;
        }
        self.over = 0.0;
        if !self.moving() {
            return;
        }
        // A spring without a swing back, in small steps.
        const W: f32 = 14.0;
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(0.004);
            left -= h;
            self.vel += (-W * W * self.pull - 2.0 * W * self.vel) * h;
            self.pull = (self.pull + self.vel * h).clamp(-1.0, 1.0);
        }
        if self.pull.abs() < 0.004 && self.vel.abs() < 0.05 {
            (self.pull, self.vel) = (0.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_list_stretches_and_springs_back() {
        let mut s = Stretch::default();
        let list = [[100, 50, 700, 550]];
        assert!(!s.fed((300.0, 300.0), 1.0, &[], None, 30.0, (800, 600)), "nothing scrolled yet");
        s.fed((300.0, 300.0), 1.0, &list, None, 30.0, (800, 600));
        assert!(s.fed((300.0, 300.0), 1.0, &[], None, 30.0, (800, 600)), "the end stops it");
        let mut most = 0.0f32;
        for _ in 0..120 {
            s.tick(1.0 / 60.0, false);
            most = most.max(s.shown().map_or(0.0, |k| k.1));
        }
        assert!(most > 0.005 && most <= STRETCH, "{most}");
        assert!(!s.moving(), "and it is over");
        // Under a finger it stays pulled, at the top the other way.
        s.fed((300.0, 300.0), -2.0, &[], Some(48.0), 0.0, (800, 600));
        s.tick(0.1, true);
        assert!(s.shown().unwrap().1 < -0.01);
    }

    fn run(g: &mut Glide) -> (f32, f32) {
        let (mut sum, mut biggest) = (0.0f32, 0.0f32);
        for _ in 0..600 {
            let d = g.step(1.0 / 60.0).1;
            sum += d;
            biggest = biggest.max(d.abs());
        }
        assert!(!g.moving());
        (sum, biggest)
    }

    #[test]
    fn a_notch_arrives_whole_in_small_steps() {
        let mut g = Glide::default();
        g.wheel((0.0, 0.0), 0.0, 2.0);
        let (sum, biggest) = run(&mut g);
        assert!((sum - 2.0).abs() < 1e-3 && biggest < 0.6, "{sum} {biggest}");
        // It sets off gently, and the next notch does not jerk it.
        g.wheel((0.0, 0.0), 0.0, 2.0);
        let mut steps = Vec::new();
        for i in 0..30 {
            if i == 7 || i == 14 {
                g.wheel((0.0, 0.0), 0.0, 2.0);
            }
            steps.push(g.step(1.0 / 60.0).1);
        }
        assert!(steps[0] < 0.13 && steps.windows(2).all(|s| (s[1] - s[0]).abs() < 0.13), "{steps:?}");
        g.stop();
        // The other way at once: no more of the first.
        g.wheel((0.0, 0.0), 0.0, 5.0);
        g.wheel((0.0, 0.0), 0.0, -1.0);
        assert!((run(&mut g).0 + 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_flick_goes_on_and_a_still_finger_does_not() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut g = Glide::default();
        for i in 0..8 {
            g.follow((0.0, 0.0), 0.0, 0.4, ms(i * 8));
        }
        g.let_go(ms(60));
        // 0.4 notches in 8 ms = 50 a second; it goes 50 / 3.2.
        let (sum, _) = run(&mut g);
        assert!((10.0..20.0).contains(&sum), "{sum}");
        g.follow((0.0, 0.0), 0.0, 0.4, ms(1000));
        g.let_go(ms(1300));
        assert!(!g.moving());
    }
}
