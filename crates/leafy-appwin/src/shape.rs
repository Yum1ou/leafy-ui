//! Small pictures out of SVG paths, without a program to draw them.

use leafy_core::Color;
use leafy_render::png::Image;

/// Corners of the outlines in `path` (`M L H V Q T Z`, both cases: what
/// Material Symbols use).
fn outlines(path: &str) -> Vec<Vec<(f32, f32)>> {
    let mut nums = Vec::new();
    let mut parts: Vec<(char, Vec<f32>)> = Vec::new();
    let mut word = String::new();
    let end = |word: &mut String, nums: &mut Vec<f32>| {
        if let Ok(v) = word.parse() {
            nums.push(v);
        }
        word.clear();
    };
    for c in path.chars() {
        match c {
            '-' | ' ' | ',' => end(&mut word, &mut nums),
            '.' if word.contains('.') => end(&mut word, &mut nums),
            c if c.is_ascii_alphabetic() => {
                end(&mut word, &mut nums);
                if let Some(p) = parts.last_mut() {
                    p.1 = std::mem::take(&mut nums);
                }
                parts.push((c, Vec::new()));
            }
            _ => {}
        }
        if c == '-' || c == '.' || c.is_ascii_digit() {
            word.push(c);
        }
    }
    end(&mut word, &mut nums);
    if let Some(p) = parts.last_mut() {
        p.1 = nums;
    }
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    // Where we are, and the last curve's handle.
    let (mut at, mut handle) = ((0.0f32, 0.0f32), None);
    for (cmd, v) in parts {
        let rel = cmd.is_ascii_lowercase();
        let step = match cmd.to_ascii_uppercase() {
            'H' | 'V' => 1,
            'Q' => 4,
            'Z' => {
                at = out.last().and_then(|o| o.first()).copied().unwrap_or(at);
                handle = None;
                continue;
            }
            _ => 2,
        };
        for (i, a) in v.chunks_exact(step).enumerate() {
            let base = if rel { at } else { (0.0, 0.0) };
            let p = |k: usize| (base.0 + a[k], base.1 + a[k + 1]);
            let from = at;
            let curve = match cmd.to_ascii_uppercase() {
                'M' if i == 0 => {
                    at = p(0);
                    out.push(vec![at]);
                    handle = None;
                    continue;
                }
                'H' => {
                    at.0 = base.0 + a[0];
                    None
                }
                'V' => {
                    at.1 = base.1 + a[0];
                    None
                }
                'Q' => {
                    at = p(2);
                    Some(p(0))
                }
                'T' => {
                    let h: (f32, f32) = handle.unwrap_or(from);
                    at = p(0);
                    Some((2.0 * from.0 - h.0, 2.0 * from.1 - h.1))
                }
                _ => {
                    at = p(0);
                    None
                }
            };
            handle = curve;
            let Some(o) = out.last_mut() else { continue };
            if let Some(h) = curve {
                for k in 1..12 {
                    let t = k as f32 / 12.0;
                    let mix = |a: f32, b: f32, c: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c;
                    o.push((mix(from.0, h.0, at.0), mix(from.1, h.1, at.1)));
                }
            }
            o.push(at);
        }
    }
    out
}

/// `path`, drawn on a 960 × 960 field whose origin is at its lower left
/// corner, `px` pixels wide.
pub fn draw(path: &str, px: u32, color: Color) -> Image {
    const SUB: usize = 5;
    let n = px.max(1) as usize;
    let k = n as f32 / 960.0;
    let lines: Vec<Vec<(f32, f32)>> = outlines(path).iter().map(|o| o.iter().map(|(x, y)| (x * k, (y + 960.0) * k)).collect()).collect();
    let mut cover = vec![0.0f32; n * n];
    for row in 0..n * SUB {
        let y = (row as f32 + 0.5) / SUB as f32;
        // Where the outlines cross this line, and which way (non-zero rule).
        let mut cuts: Vec<(f32, i32)> = Vec::new();
        for o in &lines {
            for i in 0..o.len() {
                let (a, b) = (o[i], o[(i + 1) % o.len()]);
                if (a.1 <= y) != (b.1 <= y) {
                    cuts.push((a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0), if b.1 > a.1 { 1 } else { -1 }));
                }
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut turns = 0;
        for w in cuts.windows(2) {
            turns += w[0].1;
            if turns != 0 {
                let (from, to) = (w[0].0.max(0.0), w[1].0.min(n as f32));
                for x in from as usize..(to.ceil().max(0.0) as usize).min(n) {
                    let part = (to.min(x as f32 + 1.0) - from.max(x as f32)).max(0.0);
                    cover[row / SUB * n + x] += part / SUB as f32;
                }
            }
        }
    }
    let rgba = cover.iter().flat_map(|c| [color.r, color.g, color.b, (c.min(1.0) * color.a as f32) as u8]).collect();
    Image { width: px.max(1), height: px.max(1), rgba }
}

/// Chess pieces of Material Symbols Rounded (Apache-2.0): pawn, knight,
/// bishop, rook, queen, king.
pub const PIECES: [&str; 6] = [
    "M240-80q-33 0-56.5-23.5T160-160v-79q0-20 9-37t24-29q69-56 103.5-113T345-520h-65q-17 0-28.5-11.5T240-560q0-17 11.5-28.5T280-600h50q-14-22-22-47t-8-53q0-75 52.5-127.5T480-880q75 0 127.5 52.5T660-700q0 28-8 53t-22 47h50q17 0 28.5 11.5T720-560q0 17-11.5 28.5T680-520h-65q14 45 48.5 102T767-305q15 12 24 29t9 37v79q0 33-23.5 56.5T720-80H240Z",
    "M280-80q-33 0-56.5-23.5T200-160v-80q0-23 12-41.5t32-29.5l196-99v-70l-139 69q-12 6-25 9t-26 3q-31 0-58.5-16T149-461q-14-27-12-57.5t19-56.5l124-185-39-58q-14-20-2-41t36-21h165q133 0 226.5 93T760-560v400q0 33-23.5 56.5T680-80H280Z",
    "M240-80q-33 0-56.5-23.5T160-160v-76q0-21 9-39.5t26-31.5q43-35 77.5-78.5T330-480h-50q-17 0-28.5-11.5T240-520q0-17 11.5-28.5T280-560h32l-40-66q-14-23-11-50.5t23-47.5l168-168q12-12 28-12t28 12l168 168q20 20 23 47.5T688-626l-40 66h32q17 0 28.5 11.5T720-520q0 17-11.5 28.5T680-480h-50q23 51 57.5 94.5T765-307q16 14 25.5 32t9.5 39v76q0 33-23.5 56.5T720-80H240Zm240-560q17 0 28.5-11.5T520-680q0-17-11.5-28.5T480-720q-17 0-28.5 11.5T440-680q0 17 11.5 28.5T480-640Z",
    "M240-80q-33 0-56.5-23.5T160-160v-85q0-17 7-32t20-26q68-62 103-131t50-126h-20q-33 0-56.5-23.5T240-640v-200q0-17 11.5-28.5T280-880h120q17 0 28.5 11.5T440-840v80h80v-80q0-17 11.5-28.5T560-880h120q17 0 28.5 11.5T720-840v200q0 33-23.5 56.5T640-560h-21q16 57 51 126t103 131q13 11 20 26.5t7 32.5v84q0 33-23.5 56.5T720-80H240Z",
    "M289-120q-29 0-51-18.5T211-186l-77-415q-37 7-65.5-17T40-680q0-33 23.5-56.5T120-760q33 0 56.5 23.5T200-680q0 14-4 26t-12 22q22 13 44.5 21.5T276-602q44 0 81.5-22t58.5-60l25-46q-19-11-30-29t-11-41q0-33 23.5-56.5T480-880q33 0 56.5 23.5T560-800q0 23-11 41t-30 29l25 46q21 38 58.5 60t81.5 22q25 0 47.5-8t44.5-21q-8-10-12-22.5t-4-26.5q0-33 23.5-56.5T840-760q33 0 56.5 23.5T920-680q0 38-28.5 62T826-601l-77 415q-5 29-27 47.5T671-120H289Z",
    "M210-560q-14-22-22-47t-8-53q0-75 52.5-127.5T360-840q21 0 41 4.5t39 14.5v-59q0-17 11.5-28.5T480-920q17 0 28.5 11.5T520-880v59q19-9 39-14t41-5q75 0 127.5 52.5T780-660q0 28-8 53t-22 47H210ZM200-80q-33 0-56.5-23.5T120-160v-80q0-33 23.5-56.5T200-320h50l10-80H160q-17 0-28.5-11.5T120-440q0-17 11.5-28.5T160-480h640q17 0 28.5 11.5T840-440q0 17-11.5 28.5T800-400H700l10 80h50q33 0 56.5 23.5T840-240v80q0 33-23.5 56.5T760-80H200Z",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_is_a_square() {
        let i = draw("M0-960h480v480H0v-480Z", 10, Color::WHITE);
        let a = |x: usize, y: usize| i.rgba[(y * 10 + x) * 4 + 3];
        assert_eq!((a(0, 0), a(4, 4), a(5, 4), a(4, 5)), (255, 255, 0, 0));
    }

    #[test]
    fn every_piece_is_a_shape_in_the_middle() {
        for p in PIECES {
            let i = draw(p, 48, Color::WHITE);
            let a = |x: usize, y: usize| i.rgba[(y * 48 + x) * 4 + 3];
            assert!(a(24, 38) > 200 && a(1, 1) == 0 && a(47, 24) == 0, "{p}");
        }
    }
}
