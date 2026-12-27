//! The effects drawn over the wallpaper (Glitter's list): up to three at once,
//! in one pass of a shader put together from just the chosen ones.

/// Key in the config, name in the settings.
pub const EFFECTS: [(&str, &str); 37] = [
    ("sway", "Swaying"),
    ("snow", "Snow"),
    ("rain", "Rain"),
    ("stars", "Stars"),
    ("fireflies", "Fireflies"),
    ("petals", "Cherry petals"),
    ("bubbles", "Bubbles"),
    ("aurora", "Northern lights"),
    ("meteors", "Shooting stars"),
    ("confetti", "Confetti"),
    ("glitter", "Glitter"),
    ("glow", "Glow under the pointer"),
    ("trail", "Trail of the pointer"),
    ("repel", "Dots running from the pointer"),
    ("equalizer", "Equalizer (music)"),
    ("rings", "Rings (music)"),
    ("orbs", "Orbs (music)"),
    ("xmb", "PS3 waves"),
    ("psp", "PSP ribbons"),
    ("ps4", "PS4 symbols"),
    ("shapes", "Material shapes"),
    ("emoji", "Emoji"),
    ("clouds", "Clouds"),
    ("flow", "Flowing colours"),
    ("dotclock", "Dot matrix clock"),
    ("dotwave", "Waving dots"),
    ("glyph", "Glyph lights (music)"),
    ("matrix", "Digital rain"),
    ("web", "Constellation"),
    ("caustics", "Light under water"),
    ("chrome", "Liquid metal"),
    ("fireworks", "Fireworks"),
    ("nebula", "Nebula"),
    ("globe", "Ball of dots"),
    ("dotbars", "Dot equalizer (music)"),
    ("lightning", "Lightning"),
    ("warp", "Flight through stars"),
];

/// Ways to draw the picture itself, one at a time: key, name.
pub const LOOKS: [(&str, &str); 23] = [
    ("dots", "Dot matrix"),
    ("led", "LED wall"),
    ("flute", "Fluted glass"),
    ("glass", "Glass shapes"),
    ("water", "Water"),
    ("lens", "Glass lens under the pointer"),
    ("fog", "Atmosphere"),
    ("mosaic", "Mosaic"),
    ("crt", "Old television"),
    ("print", "Newspaper print"),
    ("noir", "Black and white with the accent"),
    ("engrave", "Engraving"),
    ("glitch", "Glitches"),
    ("heat", "Thermal camera"),
    ("stained", "Stained glass"),
    ("blackhole", "Black hole"),
    ("bricks", "Toy bricks"),
    ("ascii", "Signs and letters"),
    ("holo", "Holographic foil"),
    ("blinds", "Dancing strips"),
    ("paint", "Oil painting"),
    ("kaleido", "Kaleidoscope"),
    ("vinyl", "Record"),
];

const LOOK_SOURCE: &str = include_str!("../../../assets/shaders/walllook.glsl");

/// The key of a known look, or none.
pub fn look(name: &str) -> Option<&'static str> {
    LOOKS.iter().find(|(k, _)| *k == name).map(|(k, _)| *k)
}

/// The look moves by itself; the others change with the pointer at most.
pub fn look_moves(name: &str) -> bool {
    matches!(name, "dots" | "led" | "glass" | "water" | "fog" | "glitch" | "heat" | "stained" | "blackhole" | "blinds" | "kaleido" | "vinyl" | "holo")
}

pub fn look_follows(name: &str) -> bool {
    matches!(name, "dots" | "led" | "glass" | "water" | "flute" | "lens" | "engrave" | "blackhole" | "holo" | "kaleido")
}

/// Smithay's texture shader with the look in it (it puts its defines in
/// place of the marker line).
pub fn look_shader(name: &str) -> String {
    let mut blocks = LOOK_SOURCE.split("\n//@ ");
    let head = blocks.next().unwrap_or("");
    let body = blocks.find_map(|b| b.split_once('\n').filter(|(n, _)| n.trim() == name)).map_or("vec3 look(vec2 uv) { return at(uv); }", |(_, b)| b);
    format!(
        "#version 100\n{head}\n{body}\nvoid main() {{\n    R = vec2(u_size.x / u_size.y, 1.0) * 1080.0;\n    vec2 uv = (v_coords - u_crop.xy) / u_crop.zw;\n    gl_FragColor = vec4(mix(at(uv), look(uv), u_k), 1.0) * alpha;\n}}\n"
    )
}

const SOURCE: &str = include_str!("../../../assets/shaders/wallfx.glsl");

pub fn known(key: &str) -> bool {
    EFFECTS.iter().any(|(k, _)| *k == key)
}

/// `sway` moves the picture itself; the rest is drawn over it.
pub fn drawn(fx: &[String; 3]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for name in fx {
        if let Some((k, _)) = EFFECTS.iter().find(|(k, _)| k == name && *k != "sway") {
            if !out.contains(k) {
                out.push(k);
            }
        }
    }
    out
}

pub fn sways(fx: &[String; 3]) -> bool {
    fx.iter().any(|f| f == "sway")
}

/// Needs the sound (`audio::levels`).
pub fn hears(fx: &[String; 3]) -> bool {
    fx.iter().any(|f| matches!(f.as_str(), "equalizer" | "rings" | "orbs" | "glyph" | "dotbars"))
}

/// Changes only with the pointer, or only with the music: no frames of its
/// own while neither moves.
pub fn still(fx: &[String; 3]) -> bool {
    drawn(fx).iter().all(|f| matches!(*f, "glow" | "trail" | "repel" | "equalizer" | "rings" | "dotclock"))
}

/// GLSL ES 1.00 without `#version` (Smithay adds it).
pub fn shader(names: &[&str]) -> String {
    let mut blocks = SOURCE.split("\n//@ ");
    let mut out = blocks.next().unwrap_or("").to_string();
    for b in blocks {
        let (name, body) = b.split_once('\n').unwrap_or((b, ""));
        if names.contains(&name.trim()) {
            out.push_str(body);
        }
    }
    out.push_str("\nvoid main() {\n    vec2 R = vec2(size.x / size.y, 1.0) * 1080.0;\n    vec2 p = v_coords * R;\n    vec4 o = vec4(0.0);\n");
    for n in names {
        out.push_str(&format!("    o = over(fx_{n}(p, R), o);\n"));
    }
    out.push_str("    gl_FragColor = o * alpha * u_k;\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_has_its_block() {
        for (k, _) in EFFECTS.iter().filter(|(k, _)| *k != "sway") {
            let s = shader(&[k]);
            assert!(s.contains(&format!("vec4 fx_{k}(vec2 p, vec2 R)")), "{k}");
            assert_eq!(s.lines().filter(|l| l.starts_with("vec4 fx_")).count(), 1, "{k}");
        }
        for (k, _) in LOOKS {
            assert_eq!(look_shader(k).lines().filter(|l| l.starts_with("vec3 look(vec2 uv)")).count(), 1, "{k}");
            assert!(look_shader(k).contains("\n//_DEFINES_\n"));
        }
        let fx = ["sway".to_string(), "snow".into(), "snow".into()];
        assert_eq!(drawn(&fx), ["snow"]);
        assert!(sways(&fx) && !hears(&fx) && !still(&fx));
    }
}
