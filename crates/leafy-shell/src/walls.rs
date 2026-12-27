//! What moves the wallpaper: the parallax, swaying and the beat, and the
//! pointer's tail for the effects drawn over it (`leafy_core::wallfx`).

use leafy_core::config::WallConfig;

/// How much bigger than the screen the picture is, so it can move.
pub const OVER: f32 = 1.06;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WallMotion {
    /// Where the picture stands, -1..1 each way.
    pub off: (f32, f32),
    /// The beat, 0..1.
    pub beat: f32,
    /// The same for the effects, whether the picture swells or not.
    pub hit: f32,
    /// The pointer, 0..1 of the screen, and four places behind it.
    pub tail: [(f32, f32); 5],
    pub bands: [f32; 8],
    sway: f32,
    /// Seconds the effects have run, at the user's speed: they stop and go
    /// on from the same place.
    pub time: f32,
}

/// The picture itself may move: it is loaded a little bigger.
pub fn moves(w: &WallConfig) -> bool {
    w.parallax || w.pulse || leafy_core::wallfx::sways(&w.fx)
}

/// What is on the wallpaper listens to the music.
pub fn listens(w: &WallConfig) -> bool {
    use leafy_core::wallfx;
    w.pulse || wallfx::hears(&w.fx) || (w.music && (!w.look.is_empty() || !wallfx::drawn(&w.fx).is_empty()))
}

impl WallMotion {
    /// Something is drawn that needs the pointer or the time.
    pub fn used(w: &WallConfig) -> bool {
        moves(w) || !w.look.is_empty() || !leafy_core::wallfx::drawn(&w.fx).is_empty()
    }

    /// One step; `true` while something still moves. `pointer` is 0..1 of
    /// the screen, `sound` asked for only when the music counts.
    pub fn tick(&mut self, w: &WallConfig, pointer: (f32, f32), sound: Option<[f32; 8]>, dt: f32) -> bool {
        let ease = |speed: f32| 1.0 - (-dt * speed).exp();
        let before = *self;
        let follow = w.parallax || !leafy_core::wallfx::drawn(&w.fx).is_empty() || leafy_core::wallfx::look_follows(&w.look);
        if follow {
            self.tail[0] = pointer;
            for i in 1..self.tail.len() {
                let to = self.tail[i - 1];
                let k = ease(22.0 - i as f32 * 2.0);
                let at = &mut self.tail[i];
                *at = (at.0 + (to.0 - at.0) * k, at.1 + (to.1 - at.1) * k);
                if (to.0 - at.0).abs() + (to.1 - at.1).abs() < 0.0008 {
                    *at = to;
                }
            }
        }
        let mut to = if w.parallax { (pointer.0 * 2.0 - 1.0, pointer.1 * 2.0 - 1.0) } else { (0.0, 0.0) };
        if leafy_core::wallfx::sways(&w.fx) {
            self.sway = (self.sway + dt) % 1000.0;
            to.0 += (self.sway * 0.75).sin() * 0.45;
            to.1 += (self.sway * 0.52).cos() * 0.35;
        }
        let k = ease(7.0);
        self.off = (self.off.0 + (to.0.clamp(-1.0, 1.0) - self.off.0) * k, self.off.1 + (to.1.clamp(-1.0, 1.0) - self.off.1) * k);
        if (to.0 - self.off.0).abs() + (to.1 - self.off.1).abs() < 0.002 {
            self.off = to;
        }
        self.bands = sound.unwrap_or_default();
        let bass = leafy_core::audio::bass(&self.bands);
        self.hit += (if w.music { bass } else { 0.0 } - self.hit) * ease(16.0);
        if self.hit < 0.004 && bass == 0.0 {
            self.hit = 0.0;
        }
        let beat = if w.pulse { bass } else { 0.0 };
        self.beat += (beat - self.beat) * ease(14.0);
        if self.beat < 0.004 && beat == 0.0 {
            self.beat = 0.0;
        }
        *self != before
    }

    pub fn run(&mut self, seconds: f32) {
        // The music carries everything along.
        self.time = (self.time + seconds * (1.0 + 1.4 * self.hit)) % 14400.0;
    }

    /// The part of a picture `w`×`h` px to show: x, y, width, height.
    pub fn crop(&self, w: f64, h: f64) -> (f64, f64, f64, f64) {
        let over = OVER as f64;
        let zoom = 1.0 + self.beat as f64 * 0.035;
        let (cw, ch) = (w / over / zoom, h / over / zoom);
        let x = (w - cw) * 0.5 * (1.0 + self.off.0.clamp(-1.0, 1.0) as f64);
        let y = (h - ch) * 0.5 * (1.0 + self.off.1.clamp(-1.0, 1.0) as f64);
        (x.clamp(0.0, w - cw), y.clamp(0.0, h - ch), cw, ch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_follows_the_pointer_stays_inside_and_rests() {
        let w = WallConfig { parallax: true, pulse: true, ..Default::default() };
        let mut m = WallMotion::default();
        for _ in 0..10 {
            assert!(m.tick(&w, (1.0, 0.0), Some([1.0; 8]), 0.016));
        }
        let (x, y, cw, ch) = m.crop(1060.0, 636.0);
        assert!(x > 30.0 && y < 25.0 && x >= 0.0 && x + cw <= 1060.01 && y + ch <= 636.01, "{x} {y} {cw} {ch}");
        for _ in 0..400 {
            m.tick(&w, (1.0, 0.0), None, 0.016);
        }
        assert!(!m.tick(&w, (1.0, 0.0), None, 0.016), "{m:?}");
        assert!(!moves(&WallConfig::default()));
    }
}
