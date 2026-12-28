//! Battery saver: what it turns down is chosen in the settings. Like "Ultra
//! Leafy" it changes the config itself and keeps what was there, so switching
//! it off brings all of it back; the processor and the screen are the shell's.

use crate::config::{Config, Section, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct SaverConfig {
    pub on: bool,
    /// On by itself at this charge (per cent), off again on the charger; 0: never.
    pub auto_at: u32,
    /// The processor's power-saving profile.
    pub cpu: bool,
    /// A still wallpaper.
    pub still: bool,
    /// No glass: nothing is blurred.
    pub flat: bool,
    /// No animations.
    pub calm: bool,
    /// The screen no brighter than this, per cent; 0: left alone.
    pub dim: u32,
    /// The screen off after this many seconds at the latest; 0: as always.
    pub screen_off_s: u32,
    /// What the settings it changed were.
    pub was: String,
}

pub const AUTO_AT: [u32; 6] = [0, 10, 15, 20, 30, 50];
pub const DIM: [u32; 6] = [0, 70, 60, 50, 40, 30];
pub const SCREEN_OFF: [u32; 5] = [0, 30, 60, 120, 300];

impl Default for SaverConfig {
    fn default() -> Self {
        Self { on: false, auto_at: 20, cpu: true, still: true, flat: true, calm: false, dim: 50, screen_off_s: 60, was: String::new() }
    }
}

impl SaverConfig {
    pub const KEYS: &'static [&'static str] = &["on", "auto_at", "cpu", "still", "flat", "calm", "dim", "screen_off", "was"];

    pub fn read(s: &Section) -> Self {
        let mut c = Self::default();
        for (key, to) in [("on", &mut c.on), ("cpu", &mut c.cpu), ("still", &mut c.still), ("flat", &mut c.flat), ("calm", &mut c.calm)] {
            if let Some(v) = s.get(key).and_then(|v| v.as_bool()) {
                *to = v;
            }
        }
        for (key, most, to) in [("auto_at", 100, &mut c.auto_at), ("dim", 100, &mut c.dim), ("screen_off", 3600, &mut c.screen_off_s)] {
            if let Some(v) = s.get(key).and_then(|v| v.as_u32()) {
                *to = v.min(most);
            }
        }
        c.was = s.get("was").and_then(|v| v.as_text()).unwrap_or_default();
        c
    }

    pub fn write(&self, s: &mut Section) {
        for (key, v) in [("on", self.on), ("cpu", self.cpu), ("still", self.still), ("flat", self.flat), ("calm", self.calm)] {
            s.set(key, Value::Bool(v));
        }
        for (key, v) in [("auto_at", self.auto_at), ("dim", self.dim), ("screen_off", self.screen_off_s)] {
            s.set(key, Value::Num(v as f64));
        }
        s.set("was", Value::Str(self.was.clone()));
    }

    fn takes(&self, key: &str) -> bool {
        match key {
            "animations" | "motion" | "jelly" | "glide" | "tail" => self.calm,
            "wave" | "look" | "fx1" | "fx2" | "fx3" | "parallax" | "pulse" => self.still,
            "blur" | "passes" | "opacity" | "refraction" | "dispersion" | "thickness" | "grain" | "backdrops" | "see_through" => self.flat,
            // Shadows and rims cost next to nothing.
            _ => false,
        }
    }
}

pub fn set(c: &mut Config, on: bool) {
    if on == c.saver.on {
        return;
    }
    let cfg = c.saver.clone();
    let mut was = String::new();
    crate::ultra::each(c, &mut |key, light, v| {
        if on {
            if cfg.takes(key) {
                was += &format!("{key}={v};");
                *v = light.to_string();
            }
        } else if *v == light {
            // (Changed by hand in the meantime: that stays.)
            if let Some(old) = cfg.was.split(';').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')) {
                *v = old.to_string();
            }
        }
    });
    c.saver.was = was;
    c.saver.on = on;
}

/// Change what it does, also while it is on.
pub fn change(c: &mut Config, f: impl FnOnce(&mut SaverConfig)) {
    let on = c.saver.on;
    set(c, false);
    f(&mut c.saver);
    set(c, on);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_turns_down_only_what_was_chosen_and_gives_it_back() {
        let mut c = Config::default();
        c.glass.blur_radius = 17.0;
        c.wall.fx[0] = "rain".into();
        let was = c.clone();
        set(&mut c, true);
        assert!(c.glass.blur_radius == 0.0 && c.wall.fx[0].is_empty() && c.theme.animations == was.theme.animations);
        // It outlives a restart, and a choice changed while it is on counts at once.
        let mut c = Config::from_doc(&crate::config::Doc::parse(&c.to_doc().to_string()).unwrap());
        assert!(c.saver.on);
        change(&mut c, |s| (s.flat, s.calm) = (false, true));
        assert!(c.glass.blur_radius == 17.0 && !c.theme.animations);
        set(&mut c, false);
        assert_eq!((c.glass.clone(), c.wall.clone(), c.theme.animations), (was.glass, was.wall, was.theme.animations));
    }
}
