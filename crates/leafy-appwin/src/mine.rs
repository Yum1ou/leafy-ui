//! Minecraft for the picture editor: a turning block or player with the
//! picture on it, the game's own textures out of its jar, and a resource
//! pack to save the changed ones into.

use crate::raster::{zip_index, zip_read, Entry, Rgba};
use leafy_render::png::Image;
use std::path::{Path, PathBuf};

const TEXTURES: &str = "assets/minecraft/textures/";
pub const PACK: &str = "Leafy";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Model {
    Block,
    /// Thin arms or not.
    Skin(bool),
}

/// A box: its corner and size in game pixels, the corner of its unfolded
/// texture (`None`: the whole picture on every side), and how much bigger
/// it is drawn (the second layer of a skin).
struct Cuboid {
    at: [f32; 3],
    size: [f32; 3],
    uv: Option<(f32, f32)>,
    grow: f32,
    mirror: bool,
}

fn parts(m: Model, old: bool) -> Vec<Cuboid> {
    let Model::Skin(slim) = m else {
        return vec![Cuboid { at: [-8.0; 3], size: [16.0; 3], uv: None, grow: 0.0, mirror: false }];
    };
    let arm = if slim { 3.0 } else { 4.0 };
    // The feet at 16, the top of the head at −16.
    let list = [
        ([-4.0, -16.0, -4.0], [8.0, 8.0, 8.0], (0.0, 0.0), (32.0, 0.0)),
        ([-4.0, -8.0, -2.0], [8.0, 12.0, 4.0], (16.0, 16.0), (16.0, 32.0)),
        ([-4.0 - arm, -8.0, -2.0], [arm, 12.0, 4.0], (40.0, 16.0), (40.0, 32.0)),
        ([4.0, -8.0, -2.0], [arm, 12.0, 4.0], (32.0, 48.0), (48.0, 48.0)),
        ([-4.0, 4.0, -2.0], [4.0, 12.0, 4.0], (0.0, 16.0), (0.0, 32.0)),
        ([0.0, 4.0, -2.0], [4.0, 12.0, 4.0], (16.0, 48.0), (0.0, 48.0)),
    ];
    let mut out = Vec::new();
    for (i, (at, size, uv, over)) in list.into_iter().enumerate() {
        // 64×32, from before 2014: the left limbs mirror the right ones, and
        // only the head has a second layer.
        let mirror = old && (i == 3 || i == 5);
        let uv = if mirror { list[i - 1].2 } else { uv };
        out.push(Cuboid { at, size, uv: Some(uv), grow: 0.0, mirror });
        if !old || i == 0 {
            out.push(Cuboid { at, size, uv: Some(over), grow: if i == 0 { 0.5 } else { 0.25 }, mirror: false });
        }
    }
    out
}

/// Frames of an animated texture: squares one under another.
pub fn frames(w: i32, h: i32) -> i32 {
    if h > w && h % w == 0 { h / w } else { 1 }
}

/// The picture on the model, turned by `yaw` and `pitch`, `n` × `n`.
pub fn paint(tex: &Image, model: Model, yaw: f32, pitch: f32, frame: i32, n: usize) -> Image {
    let (tw, th) = (tex.width as i32, tex.height as i32);
    let boxes = parts(model, model != Model::Block && th * 2 == tw);
    let k = tw as f32 / 64.0;
    let top = frame.rem_euclid(frames(tw, th)) * tw;
    let texel = |x: f32, y: f32| -> Rgba {
        let (x, y) = ((x.floor() as i32).clamp(0, tw - 1), (y.floor() as i32).clamp(0, th - 1));
        let o = ((y * tw + x) * 4) as usize;
        tex.rgba[o..o + 4].try_into().unwrap()
    };
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    // From the view to the model: undo the pitch, then the yaw.
    let turn = |v: [f32; 3]| {
        let (y, z) = (v[1] * cp - v[2] * sp, v[1] * sp + v[2] * cp);
        [v[0] * cy + z * sy, y, -v[0] * sy + z * cy]
    };
    let dir = turn([0.0, 0.0, 1.0]);
    let (right, down) = (turn([1.0, 0.0, 0.0]), turn([0.0, 1.0, 0.0]));
    let reach = if model == Model::Block { 14.2 } else { 18.5 };
    let step = 2.0 * reach / n as f32;
    let mut rgba = vec![0u8; n * n * 4];
    for py in 0..n {
        for px in 0..n {
            let (a, b) = ((px as f32 + 0.5) * step - reach, (py as f32 + 0.5) * step - reach);
            let from: [f32; 3] = std::array::from_fn(|i| right[i] * a + down[i] * b - dir[i] * 64.0);
            let mut hits: Vec<(f32, Rgba, f32)> = Vec::new();
            for c in &boxes {
                let (lo, hi): ([f32; 3], [f32; 3]) = (std::array::from_fn(|i| c.at[i] - c.grow), std::array::from_fn(|i| c.at[i] + c.size[i] + c.grow));
                let (mut near, mut far) = ((f32::MIN, 0), (f32::MAX, 0));
                for i in 0..3 {
                    if dir[i].abs() < 1e-6 {
                        if from[i] < lo[i] || from[i] > hi[i] {
                            near.0 = f32::MAX;
                        }
                        continue;
                    }
                    let (t0, t1) = ((lo[i] - from[i]) / dir[i], (hi[i] - from[i]) / dir[i]);
                    let (t0, t1) = (t0.min(t1), t0.max(t1));
                    if t0 > near.0 {
                        near = (t0, i);
                    }
                    if t1 < far.0 {
                        far = (t1, i);
                    }
                }
                if near.0 >= far.0 {
                    continue;
                }
                for ((t, axis), front) in [(near, true), (far, false)] {
                    // 0..1 across the box.
                    let p: [f32; 3] = std::array::from_fn(|i| ((from[i] + dir[i] * t - lo[i]) / (hi[i] - lo[i])).clamp(0.0, 0.9999));
                    let low = (dir[axis] > 0.0) == front;
                    // (across, down) on the side as it is seen from outside.
                    let (u, v) = match (axis, low) {
                        (0, true) => (1.0 - p[2], p[1]),
                        (0, false) => (p[2], p[1]),
                        (1, _) => (p[0], 1.0 - p[2]),
                        (_, true) => (p[0], p[1]),
                        _ => (1.0 - p[0], p[1]),
                    };
                    let light = [[0.72, 0.72], [1.0, 0.5], [0.88, 0.6]][axis][!low as usize];
                    let col = match c.uv {
                        None => texel(u * tw as f32, top as f32 + v * tw.min(th) as f32),
                        Some((x, y)) => {
                            let [w, h, d] = c.size;
                            let u = if c.mirror { 1.0 - u } else { u };
                            // Unfolded: top and bottom over right, front, left, back.
                            let low = low != (c.mirror && axis == 0);
                            let (ox, oy, fw, fh) = match (axis, low) {
                                (1, true) => (d, 0.0, w, d),
                                (1, false) => (d + w, 0.0, w, d),
                                (0, true) => (0.0, d, d, h),
                                (2, true) => (d, d, w, h),
                                (0, false) => (d + w, d, d, h),
                                _ => (2.0 * d + w, d, w, h),
                            };
                            texel((x + ox + u * fw) * k, (y + oy + v * fh) * k)
                        }
                    };
                    if col[3] > 0 {
                        hits.push((t, col, light));
                    }
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut out, mut left) = ([0f32; 3], 1f32);
            for (_, c, light) in hits {
                let a = left * c[3] as f32 / 255.0;
                (0..3).for_each(|i| out[i] += c[i] as f32 * light * a);
                left -= a;
                if left < 0.004 {
                    break;
                }
            }
            let a = 1.0 - left;
            if a > 0.0 {
                let o = (py * n + px) * 4;
                (0..3).for_each(|i| rgba[o + i] = (out[i] / a + 0.5).min(255.0) as u8);
                rgba[o + 3] = (a * 255.0 + 0.5) as u8;
            }
        }
    }
    Image { width: n as u32, height: n as u32, rgba }
}

/// A plain player to paint over.
pub fn plain_skin() -> Image {
    let mut img = Image { width: 64, height: 64, rgba: vec![0; 64 * 64 * 4] };
    let mut fill = |x: i32, y: i32, w: i32, h: i32, c: [u8; 3]| {
        for yy in y..y + h {
            for xx in x..x + w {
                // A little life, so that the sides can be told apart.
                let n = ((xx * 7 + yy * 13 + xx * yy) % 5) as u8 * 3;
                let o = ((yy * 64 + xx) * 4) as usize;
                img.rgba[o..o + 4].copy_from_slice(&[c[0].saturating_sub(n), c[1].saturating_sub(n), c[2].saturating_sub(n), 255]);
            }
        }
    };
    const FACE: [u8; 3] = [236, 188, 160];
    const HAIR: [u8; 3] = [120, 72, 52];
    const SHIRT: [u8; 3] = [150, 130, 235];
    const LEGS: [u8; 3] = [62, 70, 110];
    fill(8, 0, 8, 8, HAIR);
    fill(16, 0, 8, 8, FACE);
    fill(0, 8, 32, 8, FACE);
    fill(0, 8, 32, 2, HAIR);
    fill(0, 10, 8, 4, HAIR);
    fill(16, 10, 16, 4, HAIR);
    for x in [9, 13] {
        fill(x, 12, 2, 1, [250, 250, 250]);
        fill(x + (x == 9) as i32, 12, 1, 1, [90, 60, 160]);
    }
    fill(11, 14, 2, 1, [205, 130, 120]);
    fill(20, 16, 16, 4, SHIRT);
    fill(16, 20, 24, 12, SHIRT);
    for (x, y) in [(40, 16), (32, 48)] {
        fill(x + 4, y, 8, 4, SHIRT);
        fill(x, y + 4, 16, 6, SHIRT);
        fill(x, y + 10, 16, 6, FACE);
    }
    for (x, y) in [(0, 16), (16, 48)] {
        fill(x + 4, y, 8, 4, LEGS);
        fill(x, y + 4, 16, 9, LEGS);
        fill(x, y + 13, 16, 3, [70, 60, 60]);
    }
    img
}

/// The textures of the newest installed game.
pub struct Game {
    jar: Vec<u8>,
    /// "block/stone", sorted.
    pub list: Vec<Entry>,
}

impl Game {
    pub fn find() -> Option<Game> {
        let home = leafy_core::paths::home();
        let mut jars: Vec<PathBuf> = Vec::new();
        let sub = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
        for dir in sub(home.join(".minecraft/versions")) {
            let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            jars.push(dir.join(format!("{name}.jar")));
        }
        // Prism, MultiMC and the like keep the jars among the libraries.
        for lib in [".local/share/PrismLauncher", ".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"] {
            for dir in sub(home.join(lib).join("libraries/com/mojang/minecraft")) {
                jars.extend(sub(dir).filter(|f| f.to_string_lossy().ends_with("-client.jar")));
            }
        }
        jars.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
        // Mod loaders have a jar of their own without the textures.
        jars.iter().take(12).find_map(|p| Game::open(p))
    }

    pub fn open(jar: &Path) -> Option<Game> {
        let bytes = std::fs::read(jar).ok()?;
        let mut list: Vec<Entry> = zip_index(&bytes)?
            .into_iter()
            .filter_map(|mut e| {
                e.name = e.name.strip_prefix(TEXTURES)?.strip_suffix(".png")?.to_string();
                Some(e)
            })
            .collect();
        if list.is_empty() {
            return None;
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Game { jar: bytes, list })
    }

    /// Which ones match: names that begin with the words come first.
    pub fn search(&self, q: &str) -> Vec<usize> {
        let q = q.trim().to_lowercase().replace(' ', "_");
        let mut found: Vec<(u8, usize, usize)> = Vec::new();
        for (i, e) in self.list.iter().enumerate() {
            let file = e.name.rsplit('/').next().unwrap_or("");
            let kind = if e.name.starts_with("block/") { 0 } else if e.name.starts_with("item/") { 1 } else { 2 };
            let rank = if q.is_empty() || file == q { 0 } else if file.starts_with(&q) { 1 } else if e.name.contains(&q) { 2 } else { continue };
            found.push((rank * 3 + kind, if q.is_empty() { 0 } else { file.len() }, i));
        }
        found.sort();
        found.into_iter().map(|f| f.2).collect()
    }

    pub fn image(&self, i: usize) -> Option<Image> {
        leafy_render::png::decode_png_limit(&zip_read(&self.jar, self.list.get(i)?)?, 1 << 24, 80 << 20)
    }

    /// The description beside it (how it is animated).
    fn note(&self, name: &str) -> Option<Vec<u8>> {
        let want = format!("{TEXTURES}{name}.png.mcmeta");
        zip_read(&self.jar, zip_index(&self.jar)?.iter().find(|e| e.name == want)?)
    }

    /// Where the changed texture goes, in the pack made for this game.
    pub fn target(&self, i: usize) -> Option<PathBuf> {
        Some(pack().join(TEXTURES).join(format!("{}.png", self.list.get(i)?.name)))
    }

    /// The files the pack needs besides the texture, written with it unless
    /// they are there: its description, and how the texture is animated.
    pub fn beside(&self, i: usize) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = vec![(pack().join("pack.mcmeta"), self.pack_note().into_bytes())];
        if let (Some(p), Some(e)) = (self.target(i), self.list.get(i)) {
            out.extend(self.note(&e.name).map(|n| (PathBuf::from(format!("{}.mcmeta", p.display())), n)));
        }
        out
    }

    fn pack_note(&self) -> String {
        let version = zip_index(&self.jar).and_then(|l| zip_read(&self.jar, l.iter().find(|e| e.name == "version.json")?)).and_then(|b| String::from_utf8(b).ok());
        let j = version.and_then(|t| leafy_core::json::parse(&t));
        let v = j.as_ref().and_then(|j| j.get("pack_version"));
        let n = |k: &str| v.and_then(|v| v.get(k)).and_then(|n| n.num()).map(|n| n as i64);
        // Since 1.21.9 a pack names the oldest and the newest format.
        let format = match (n("resource_major"), n("resource")) {
            (Some(m), _) => format!("\"min_format\": {m}, \"max_format\": {m}"),
            (_, Some(m)) if m > 64 => format!("\"min_format\": {m}, \"max_format\": {m}"),
            (_, m) => format!("\"pack_format\": {}", m.unwrap_or(34)),
        };
        format!("{{\n  \"pack\": {{ {format}, \"description\": \"LeafyUI\" }}\n}}\n")
    }
}

pub fn pack() -> PathBuf {
    leafy_core::paths::home().join(".minecraft/resourcepacks").join(PACK)
}

/// Write how fast the frames change (in ticks, 20 a second) beside `png`.
pub fn save_animation(png: &Path, ticks: i32) -> std::io::Result<()> {
    leafy_core::fsio::save(&PathBuf::from(format!("{}.mcmeta", png.display())), format!("{{ \"animation\": {{ \"frametime\": {ticks} }} }}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(i: &Image, x: usize, y: usize) -> [u8; 4] {
        let o = (y * i.width as usize + x) * 4;
        i.rgba[o..o + 4].try_into().unwrap()
    }

    /// With the game installed every one of its textures must open.
    #[test]
    fn the_games_textures_open() {
        let Some(g) = Game::find() else { return };
        let bad: Vec<&str> = (0..g.list.len()).filter(|i| g.image(*i).is_none()).map(|i| g.list[i].name.as_str()).collect();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(g.list[g.search("diamond sword")[0]].name, "item/diamond_sword");
        assert!(g.pack_note().contains("_format"));
    }

    #[test]
    fn a_block_shows_its_side_upright() {
        // The left half red, the upper right blue.
        let mut t = Image { width: 16, height: 16, rgba: Vec::new() };
        t.rgba = (0..256).flat_map(|i| if i % 16 < 8 { [255, 0, 0, 255] } else if i < 128 { [0, 0, 255, 255] } else { [0, 255, 0, 255] }).collect();
        let v = paint(&t, Model::Block, 0.0, 0.0, 0, 100);
        assert!(at(&v, 35, 50)[0] > 200 && at(&v, 65, 35)[2] > 200 && at(&v, 65, 65)[1] > 200);
        assert_eq!(at(&v, 2, 2)[3], 0, "nothing beside the block");
    }

    #[test]
    fn the_player_looks_at_us() {
        let skin = plain_skin();
        let v = paint(&skin, Model::Skin(false), 0.0, 0.0, 0, 370);
        // 10 pixels of the view for one of the game; the face is 8 wide.
        let eye = at(&v, 185 - 40 + 15, 185 - 160 + 45);
        assert!(eye[0] > 180 && eye[2] > 180, "{eye:?}");
        let shirt = at(&v, 185, 185);
        assert!(shirt[2] > shirt[0], "{shirt:?}");
        assert_eq!(at(&v, 185 - 60, 60)[3], 0, "no arms beside the head");
        assert!(at(&v, 185 - 60, 185)[3] == 255 && at(&v, 185 - 90, 185)[3] == 0);
        assert_eq!((frames(16, 64), frames(16, 40), frames(64, 64)), (4, 1, 1));
    }
}
