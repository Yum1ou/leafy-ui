//! "Ultra Leafy": the interface made flat and light, with one switch. The
//! costly things (glass, blur, shadows, moving wallpapers, animations) are
//! turned off in the config itself, and what they were is kept beside it, so
//! that switching back brings every one of them back as it was.

use crate::config::Config;

/// Every setting it touches: its name, itself as text, and the light value.
pub(crate) fn each(c: &mut Config, f: &mut dyn FnMut(&str, &str, &mut String)) {
    macro_rules! go {
        ($($key:literal, $at:expr, $light:literal;)*) => {$(
            let mut s = $at.to_string();
            f($key, $light, &mut s);
            #[allow(irrefutable_let_patterns)] // a String always parses
            if let Ok(v) = s.parse() {
                $at = v;
            }
        )*};
    }
    go! {
        "blur", c.glass.blur_radius, "0";
        "passes", c.glass.blur_passes, "1";
        "opacity", c.glass.opacity, "1";
        "refraction", c.glass.refraction, "0";
        "dispersion", c.glass.dispersion, "0";
        "thickness", c.glass.thickness, "0";
        "rim", c.glass.border, "0";
        "grain", c.glass.noise, "0";
        "animations", c.theme.animations, "false";
        "wave", c.theme.music_wave, "false";
        "motion", c.motion_blur, "0";
        "jelly", c.window_jelly, "0";
        "glide", c.window_glide, "0";
        "tail", c.cursor_tail, "false";
        "backdrops", c.decor.window_blur, "false";
        "shadow", c.decor.frame_shadow, "false";
        "see_through", c.decor.inact_opacity, "1";
        "look", c.wall.look, "";
        "fx1", c.wall.fx[0], "";
        "fx2", c.wall.fx[1], "";
        "fx3", c.wall.fx[2], "";
        "parallax", c.wall.parallax, "false";
        "pulse", c.wall.pulse, "false";
    }
}

pub fn set(c: &mut Config, on: bool) {
    if on == c.ultra.is_some() {
        return;
    }
    if on {
        let mut was = String::new();
        each(c, &mut |key, light, v| {
            was += &format!("{key}={v};");
            *v = light.to_string();
        });
        c.ultra = Some(was);
    } else {
        let was = c.ultra.take().unwrap_or_default();
        each(c, &mut |key, light, v| {
            // Changed by hand in the meantime: that stays.
            if *v != light {
                return;
            }
            if let Some(old) = was.split(';').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')) {
                *v = old.to_string();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_flat_and_comes_back_whole() {
        let mut c = Config::default();
        c.glass.refraction = 0.35;
        c.wall.fx[1] = "rain".into();
        c.window_jelly = 0.7;
        let was = c.clone();
        set(&mut c, true);
        assert!(!c.theme.animations && c.glass.blur_radius == 0.0 && c.wall.fx[1].is_empty());
        assert!(!c.decor.window_blur);
        // The switch outlives a restart.
        let mut c = Config::from_doc(&crate::config::Doc::parse(&c.to_doc().to_string()).unwrap());
        set(&mut c, true);
        set(&mut c, false);
        assert_eq!((c.glass.blur_radius, c.glass.refraction, c.window_jelly, c.theme.animations), (was.glass.blur_radius, 0.35, 0.7, was.theme.animations));
        assert_eq!((c.wall.fx.clone(), c.decor.clone(), c.ultra.clone()), (was.wall.fx.clone(), was.decor.clone(), None));
    }
}
