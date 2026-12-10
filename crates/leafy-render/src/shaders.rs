//! Shader sources, compiled into the binary.
//!
//! Keeping GLSL in the crate (instead of runtime files) means there is no
//! asset path to configure, no missing-shader failure at 2 a.m. and no extra
//! directory to install. The sources are small — ~8 KB total.

pub const GLASS_VERT: &str = include_str!("../assets/shaders/glass.vert");
pub const GLASS_FRAG: &str = include_str!("../assets/shaders/glass.frag");
pub const SQUIRCLE_FRAG: &str = include_str!("../assets/shaders/squircle.frag");
pub const TEXT_FRAG: &str = include_str!("../assets/shaders/text.frag");
pub const BLUR_DOWN_FRAG: &str = include_str!("../assets/shaders/blur_down.frag");
pub const BLUR_UP_FRAG: &str = include_str!("../assets/shaders/blur_up.frag");
pub const SHADOW_FRAG: &str = include_str!("../assets/shaders/shadow.frag");

/// All vertex/fragment sources and the names the backend binds.
pub const ALL: &[(&str, &str)] = &[
    ("glass.vert", GLASS_VERT),
    ("glass.frag", GLASS_FRAG),
    ("squircle.frag", SQUIRCLE_FRAG),
    ("text.frag", TEXT_FRAG),
    ("blur_down.frag", BLUR_DOWN_FRAG),
    ("blur_up.frag", BLUR_UP_FRAG),
    ("shadow.frag", SHADOW_FRAG),
];

/// Uniform names used by the glass program; `leafy-compositor` uploads them by
/// these names and the settings UI exposes the same knobs.
pub const GLASS_UNIFORMS: &[&str] = &[
    "u_backdrop",
    "u_glass",
    "u_glass2",
    "u_shape",
    "u_tint",
    "u_extra",
    "u_screen",
    "u_surface",
    "u_offset",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shader_is_glsl_es_300() {
        for (name, src) in ALL {
            assert!(
                src.starts_with("#version 300 es"),
                "{name} must start with the ES 3.0 header for desktop and mobile GL"
            );
        }
    }

    #[test]
    fn glass_shader_declares_every_uniform() {
        for name in GLASS_UNIFORMS {
            assert!(
                GLASS_FRAG.contains(name) || GLASS_VERT.contains(name),
                "uniform {name} is declared in Rust but not in GLSL"
            );
        }
    }

    #[test]
    fn glass_is_refractive_and_borderless() {
        assert!(GLASS_FRAG.contains("refr"), "refraction term missing");
        assert!(GLASS_FRAG.contains("dispersion"));
        assert!(
            !GLASS_FRAG.contains("u_border") && !GLASS_FRAG.contains("rim_highlight"),
            "no decorative border may be added back"
        );
    }

    #[test]
    fn outputs_are_premultiplied() {
        for (name, src) in [
            ("glass", GLASS_FRAG),
            ("squircle", SQUIRCLE_FRAG),
            ("text", TEXT_FRAG),
            ("shadow", SHADOW_FRAG),
        ] {
            let premultiplied = src.contains("rgb * alpha")
                || src.contains("rgb * a")
                || src.contains("bg, 0.0, 1.0) * alpha");
            assert!(premultiplied, "{name} must output premultiplied alpha");
        }
    }

    #[test]
    fn shaders_are_not_empty() {
        for (name, src) in ALL {
            assert!(src.len() > 200, "{name} looks truncated");
        }
    }
}
