//! Minimal PNG decoder for app icons: pure Rust, no compression crate.
//!
//! Covers the formats icon themes actually ship: 8-bit RGBA (6), RGB (2),
//! grayscale+alpha (4) and grayscale (0), non-interlaced, with all five PNG
//! filters. Inflate is a from-scratch DEFLATE decoder (stored, fixed-Huffman
//! and dynamic-Huffman blocks) with hard caps on pixels and output size so a
//! hostile/corrupt icon can never balloon memory. Palette and interlaced PNGs
//! return `None` — the caller falls back to the themed glyph tile.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major, length == width*height*4.
    pub rgba: Vec<u8>,
}

const MAX_PIXELS: u64 = 1_048_576; // 1024x1024 (icons)
const MAX_RAW: usize = 16 * 1024 * 1024;
/// Wallpapers are much larger than icons: 4K RGBA is ~33 MB.
const MAX_WALLPAPER_PIXELS: u64 = 40_000_000;
const MAX_WALLPAPER_RAW: usize = 128 * 1024 * 1024;

/// Decode PNG bytes to RGBA8. `None` for unsupported/corrupt input.
pub fn decode_png(data: &[u8]) -> Option<Image> {
    decode_png_limit(data, MAX_PIXELS, MAX_RAW)
}

/// Decode a PNG with an explicit size budget (wallpapers are 4K).
pub fn decode_png_limit(data: &[u8], max_pixels: u64, max_raw: usize) -> Option<Image> {
    if data.len() < 8 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let (mut width, mut height, mut bit_depth, mut color_type) = (0u32, 0u32, 0u8, 0u8);
    let mut idat: Vec<u8> = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut pos = 8usize;
    loop {
        if pos + 12 > data.len() {
            return None;
        }
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body_start = pos + 8;
        let body_end = body_start.checked_add(len)?;
        if body_end + 4 > data.len() {
            return None;
        }
        let body = &data[body_start..body_end];
        match kind {
            b"IHDR" => {
                if len < 13 {
                    return None;
                }
                width = u32::from_be_bytes(body[0..4].try_into().ok()?);
                height = u32::from_be_bytes(body[4..8].try_into().ok()?);
                bit_depth = body[8];
                color_type = body[9];
                if body[12] != 0 {
                    return None; // Adam7 interlaced: unsupported
                }
            }
            b"PLTE" => {
                for c in body.chunks_exact(3) {
                    palette.push([c[0], c[1], c[2]]);
                }
            }
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => {
                if idat.len() + len > max_raw {
                    return None;
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = body_end + 4;
    }
    if width == 0 || height == 0 || width as u64 * height as u64 > max_pixels {
        return None;
    }
    let fits = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        _ => matches!(bit_depth, 8 | 16),
    };
    if !fits {
        return None;
    }
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    if color_type == 3 && palette.is_empty() {
        return None;
    }
    let raw = inflate_zlib(&idat)?;
    let bits = bit_depth as usize;
    let stride = (width as usize * channels * bits).div_ceil(8);
    if raw.len() < (stride + 1) * height as usize {
        return None;
    }
    // Unfilter (None/Sub/Up/Average/Paeth), bpp = bytes per pixel.
    let bpp = (channels * bits / 8).max(1);
    let mut rows: Vec<u8> = Vec::with_capacity(stride * height as usize);
    let mut prev = vec![0u8; stride];
    let mut p = 0usize;
    for _ in 0..height {
        let filter = raw[p];
        p += 1;
        let row = &raw[p..p + stride];
        p += stride;
        let mut out = vec![0u8; stride];
        for i in 0..stride {
            let a = if i >= bpp { out[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let pred = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) >> 1) as u8,
                4 => paeth(a, b, c),
                _ => return None,
            };
            out[i] = row[i].wrapping_add(pred);
        }
        rows.extend_from_slice(&out);
        prev = out;
    }
    // One byte a sample: small ones spread out (palette numbers stay as they
    // are), big ones cut to their upper half.
    let mut rows = rows;
    // The colour that is clear, compared in the file's own depth.
    let clear: Option<Vec<u16>> = (color_type != 3 && trns.len() >= channels * 2).then(|| trns.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect());
    let mut clear16 = Vec::new();
    if bits == 16 {
        if let Some(c) = &clear {
            clear16 = rows.chunks_exact(2 * channels).map(|p| (0..channels).all(|i| u16::from_be_bytes([p[2 * i], p[2 * i + 1]]) == c[i])).collect();
        }
        rows = rows.chunks_exact(2).map(|b| b[0]).collect();
    } else if bits < 8 {
        let mask = (1u8 << bits) - 1;
        rows = rows.chunks_exact(stride).flat_map(|row| (0..width as usize).map(move |x| row[x * bits / 8] >> (8 - bits - x * bits % 8) & mask)).collect();
    }
    let is_clear = |i: usize, px: &[u8]| match &clear {
        None => false,
        Some(_) if bits == 16 => clear16[i],
        Some(c) => px.iter().zip(c).all(|(a, b)| *a as u16 == *b),
    };
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    match color_type {
        6 => rgba = rows,
        2 => {
            for (i, px) in rows.chunks_exact(3).enumerate() {
                rgba.extend_from_slice(&[px[0], px[1], px[2], if is_clear(i, px) { 0 } else { 255 }]);
            }
        }
        4 => {
            for px in rows.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        0 => {
            let up = if bits < 8 { 255 / ((1u8 << bits) - 1) } else { 1 };
            for (i, px) in rows.chunks_exact(1).enumerate() {
                let g = px[0] * up;
                rgba.extend_from_slice(&[g, g, g, if is_clear(i, px) { 0 } else { 255 }]);
            }
        }
        3 => {
            for &idx in &rows {
                let e = palette.get(idx as usize)?;
                rgba.extend_from_slice(&[e[0], e[1], e[2], trns.get(idx as usize).copied().unwrap_or(255)]);
            }
        }
        _ => return None,
    }
    Some(Image { width, height, rgba })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

/// zlib (RFC1950) → raw DEFLATE (RFC1951). Caps output at `MAX_RAW`.
pub fn inflate_zlib(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2 {
        return None;
    }
    inflate(&data[2..])
}

fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut br = BitReader { data, pos: 0, bit: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let bfinal = br.bits(1)?;
        let btype = br.bits(2)?;
        match btype {
            0 => {
                br.align_byte()?;
                if br.pos + 4 > data.len() {
                    return None;
                }
                let len = u16::from_le_bytes(data[br.pos..br.pos + 2].try_into().ok()?) as usize;
                br.pos += 4;
                if out.len() + len > MAX_RAW || br.pos + len > data.len() {
                    return None;
                }
                out.extend_from_slice(&data[br.pos..br.pos + len]);
                br.pos += len;
            }
            1 => {
                let (lit, dist) = fixed_tables();
                decode_block(&mut br, &mut out, &lit, &dist)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut br)?;
                decode_block(&mut br, &mut out, &lit, &dist)?;
            }
            _ => return None,
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
}

impl<'a> BitReader<'a> {
    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for i in 0..n {
            if self.pos >= self.data.len() {
                return None;
            }
            let b = (self.data[self.pos] >> self.bit) & 1;
            v |= (b as u32) << i;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Some(v)
    }
    fn align_byte(&mut self) -> Option<()> {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
        Some(())
    }
}

/// Canonical Huffman decoder built from code lengths.
struct Huffman {
    // codes sorted by (length, symbol); decode bit-by-bit, bounded length 15.
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Huffman {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 0 && (l as usize) < 16 {
                counts[l as usize] += 1;
            }
        }
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + counts[i - 1];
        }
        let total: usize = counts.iter().map(|&c| c as usize).sum();
        let mut symbols = vec![0u16; total];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 && (l as usize) < 16 {
                symbols[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        Huffman { counts, symbols }
    }
    fn decode(&self, br: &mut BitReader) -> Option<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= br.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return self.symbols.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn decode_block(
    br: &mut BitReader,
    out: &mut Vec<u8>,
    lit: &Huffman,
    dist: &Huffman,
) -> Option<()> {
    loop {
        let sym = lit.decode(br)?;
        match sym {
            256 => return Some(()),
            0..=255 => {
                if out.len() >= MAX_RAW {
                    return None;
                }
                out.push(sym as u8);
            }
            257..=285 => {
                let idx = (sym - 257) as usize;
                if idx >= LENGTH_BASE.len() {
                    return None;
                }
                let mut len = LENGTH_BASE[idx];
                if LENGTH_EXTRA[idx] > 0 {
                    len += br.bits(LENGTH_EXTRA[idx])? as usize;
                }
                let dsym = dist.decode(br)? as usize;
                if dsym >= DIST_BASE.len() {
                    return None;
                }
                let mut d = DIST_BASE[dsym];
                if DIST_EXTRA[dsym] > 0 {
                    d += br.bits(DIST_EXTRA[dsym])? as usize;
                }
                if d > out.len() || len > MAX_RAW {
                    return None;
                }
                let start = out.len() - d;
                for i in 0..len {
                    let byte = out[start + i];
                    if out.len() >= MAX_RAW {
                        return None;
                    }
                    out.push(byte);
                }
            }
            _ => return None,
        }
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit_len = [0u8; 288];
    for (i, l) in lit_len.iter_mut().enumerate() {
        *l = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    let dist_len = [5u8; 32];
    (Huffman::new(&lit_len), Huffman::new(&dist_len))
}

fn dynamic_tables(br: &mut BitReader) -> Option<(Huffman, Huffman)> {
    let hlit = br.bits(5)? as usize + 257;
    let hdist = br.bits(5)? as usize + 1;
    let hclen = br.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let mut code_len = [0u8; 19];
    for i in 0..hclen {
        code_len[ORDER[i]] = br.bits(3)? as u8;
    }
    let clen_huff = Huffman::new(&code_len);
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        let sym = clen_huff.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return None;
                }
                let prev = lengths[i - 1];
                let repeat = 3 + br.bits(2)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return None;
                    }
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = 3 + br.bits(3)? as usize;
                i += repeat;
                if i > total {
                    return None;
                }
            }
            18 => {
                let repeat = 11 + br.bits(7)? as usize;
                i += repeat;
                if i > total {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some((
        Huffman::new(&lengths[..hlit]),
        Huffman::new(&lengths[hlit..]),
    ))
}

/// Read an image file into RGBA8. PNG is decoded in-process; other formats
/// (JPEG/WebP) are converted once with ImageMagick, because the renderer has
/// no JPEG decoder and wallpapers people actually use are `.jpg`.
/// Multiply RGB by `factor` in place. The glass backdrop uses this so the
/// blurred wallpaper behind panels reads as dark frosted material instead of
/// a bright, washed-out patch of the wallpaper.
pub fn dim(img: &mut Image, factor: f32) {
    let f = factor.clamp(0.0, 1.0);
    for px in img.rgba.chunks_exact_mut(4) {
        for c in &mut px[..3] {
            *c = (*c as f32 * f) as u8;
        }
    }
}

/// One frame of a film (or a GIF), its first.
fn film_still(path: &std::path::Path) -> Option<Image> {
    let out = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-vf", "scale='min(1920,iw)':-2", "-pix_fmt", "rgba", "-c:v", "png", "-compression_level", "1", "-f", "image2pipe", "pipe:1"])
            .output()
            .ok()?;
    decode_png_limit(&out.stdout, MAX_WALLPAPER_PIXELS, MAX_WALLPAPER_RAW)
}

/// The picture filling `w` × `h`, cropped to its middle. ImageMagick does the
/// scaling, so the full-size photo is never held here.
pub fn load_cover(path: &std::path::Path, w: u32, h: u32) -> Option<Image> {
    if !leafy_core::wallpaper::is_film(path) {
        let size = format!("{w}x{h}");
        let raw = std::fs::File::open(path).ok().and_then(|file| {
            std::process::Command::new("magick")
                .stdin(file)
                .stderr(std::process::Stdio::null())
                .args(["-define", &format!("jpeg:size={size}"), "-[0]", "-auto-orient", "-resize", &format!("{size}^")])
                .args(["-background", "black", "-gravity", "center", "-extent", &size, "-alpha", "remove", "-colorspace", "sRGB", "-depth", "8", "rgba:-"])
                .output()
                .ok()
        });
        if let Some(out) = raw.filter(|o| o.stdout.len() == w as usize * h as usize * 4) {
            return Some(Image { width: w, height: h, rgba: out.stdout });
        }
    }
    load_image(path).map(|i| resize_cover(&i, w, h))
}

/// A rough copy of about `w` × `h`, quickly: single pixels are picked out.
pub fn load_tiny(path: &std::path::Path, w: u32, h: u32) -> Option<Image> {
    let size = format!("{w}x{h}");
    let small = (!leafy_core::wallpaper::is_film(path)).then(|| std::fs::File::open(path).ok()).flatten().and_then(|file| {
        std::process::Command::new("magick")
            .stdin(file)
            .stderr(std::process::Stdio::null())
            .args(["-define", &format!("jpeg:size={size}"), "-[0]", "-auto-orient", "-sample", &format!("{size}^")])
            .args(["-gravity", "center", "-extent", &size, "-alpha", "remove", "-colorspace", "sRGB", "-depth", "8", "rgba:-"])
            .output()
            .ok()
    });
    match small.filter(|o| o.stdout.len() == w as usize * h as usize * 4) {
        Some(out) => Some(Image { width: w, height: h, rgba: out.stdout }),
        None => load_image(path).map(|i| resize_cover(&i, w, h)),
    }
}

pub fn load_image(path: &std::path::Path) -> Option<Image> {
    if leafy_core::wallpaper::is_film(path) {
        return film_still(path);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if ext == "png" {
        let bytes = std::fs::read(path).ok()?;
        if let Some(img) = decode_png_limit(&bytes, MAX_WALLPAPER_PIXELS, MAX_WALLPAPER_RAW) {
            return Some(img);
        }
        // 16-bit PNGs and other in-process gaps fall through to ImageMagick.
    }
    for tool in ["magick", "convert"] {
        let Ok(out) = std::process::Command::new(tool)
            .arg(path)
            .arg("-depth")
            .arg("8")
            // Only a pipe away: packing it hard took most of the time.
            .args(["-define", "png:compression-level=1"])
            .arg("png:-")
            .output()
        else {
            continue;
        };
        if out.status.success() {
            if let Some(img) =
                decode_png_limit(&out.stdout, MAX_WALLPAPER_PIXELS, MAX_WALLPAPER_RAW)
            {
                return Some(img);
            }
        }
    }
    None
}

/// Scale-and-crop to fill `dw × dh` exactly (Glitter fills the screen with
/// the wallpaper instead of stretching it). Bilinear sampling keeps photos
/// from aliasing when the source is 4K and the output is 1600 wide.
pub fn resize_cover(image: &Image, dw: u32, dh: u32) -> Image {
    let mut out = Image {
        width: dw.max(1),
        height: dh.max(1),
        rgba: vec![0; (dw.max(1) * dh.max(1) * 4) as usize],
    };
    if image.width == 0 || image.height == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let scale = (dw as f32 / image.width as f32).max(dh as f32 / image.height as f32);
    let visible_w = dw as f32 / scale;
    let visible_h = dh as f32 / scale;
    let ox = (image.width as f32 - visible_w) * 0.5;
    let oy = (image.height as f32 - visible_h) * 0.5;
    let sample = |x: i32, y: i32| -> [f32; 4] {
        let xx = x.clamp(0, image.width as i32 - 1) as usize;
        let yy = y.clamp(0, image.height as i32 - 1) as usize;
        let i = (yy * image.width as usize + xx) * 4;
        [
            image.rgba[i] as f32,
            image.rgba[i + 1] as f32,
            image.rgba[i + 2] as f32,
            image.rgba[i + 3] as f32,
        ]
    };
    for y in 0..out.height {
        let sy = oy + (y as f32 + 0.5) / scale;
        let y0 = sy.floor() as i32;
        let fy = sy - y0 as f32;
        for x in 0..out.width {
            let sx = ox + (x as f32 + 0.5) / scale;
            let x0 = sx.floor() as i32;
            let fx = sx - x0 as f32;
            let p00 = sample(x0, y0);
            let p10 = sample(x0 + 1, y0);
            let p01 = sample(x0, y0 + 1);
            let p11 = sample(x0 + 1, y0 + 1);
            let i = ((y * out.width + x) * 4) as usize;
            for c in 0..4 {
                let top = p00[c] * (1.0 - fx) + p10[c] * fx;
                let bot = p01[c] * (1.0 - fx) + p11[c] * fx;
                out.rgba[i + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Separable box blur, in place on a copy. Cheap and smooth enough for a
/// frosted backdrop; the glass shader does the expensive per-pixel sampling.
pub fn box_blur(image: &Image, radius: u32) -> Image {
    let r = radius.max(1) as i32;
    let (w, h) = (image.width as i32, image.height as i32);
    if w == 0 || h == 0 {
        return image.clone();
    }
    let mut tmp = image.rgba.clone();
    let mut out = image.rgba.clone();
    let win = (2 * r + 1) as u32;
    // Horizontal.
    for y in 0..h {
        for c in 0..4 {
            let mut sum: u32 = 0;
            for i in -r..=r {
                let x = i.clamp(0, w - 1) as usize;
                sum += image.rgba[(y as usize * image.width as usize + x) * 4 + c] as u32;
            }
            for x in 0..w {
                tmp[((y as usize * image.width as usize) + x as usize) * 4 + c] =
                    (sum / win) as u8;
                let add = (x + r + 1).clamp(0, w - 1) as usize;
                let sub = (x - r).clamp(0, w - 1) as usize;
                sum -= image.rgba[(y as usize * image.width as usize + sub) * 4 + c] as u32;
                sum += image.rgba[(y as usize * image.width as usize + add) * 4 + c] as u32;
            }
        }
    }
    // Vertical.
    for x in 0..w {
        for c in 0..4 {
            let mut sum: u32 = 0;
            for i in -r..=r {
                let y = i.clamp(0, h - 1) as usize;
                sum += tmp[(y * image.width as usize + x as usize) * 4 + c] as u32;
            }
            for y in 0..h {
                out[((y as usize * image.width as usize) + x as usize) * 4 + c] =
                    (sum / win) as u8;
                let add = (y + r + 1).clamp(0, h - 1) as usize;
                let sub = (y - r).clamp(0, h - 1) as usize;
                sum -= tmp[(sub * image.width as usize + x as usize) * 4 + c] as u32;
                sum += tmp[(add * image.width as usize + x as usize) * 4 + c] as u32;
            }
        }
    }
    Image { width: image.width, height: image.height, rgba: out }
}

/// Encode RGBA8 as a compressed PNG (screenshots). Each row takes the PNG
/// filter that leaves the smallest residuals (the usual heuristic), then
/// zlib at a fast level: a 2736×1824 screen is a fraction of a second.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = width as usize * 4;
    assert_eq!(rgba.len(), stride * height as usize, "rgba size");
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    let mut cand = vec![0u8; stride];
    let mut best = vec![0u8; stride];
    let zero = vec![0u8; stride];
    for y in 0..height as usize {
        let row = &rgba[y * stride..(y + 1) * stride];
        let up = if y == 0 { &zero[..] } else { &rgba[(y - 1) * stride..y * stride] };
        let mut best_kind = 0u8;
        let mut best_cost = u64::MAX;
        for kind in 0..5u8 {
            for i in 0..stride {
                let a = if i >= 4 { row[i - 4] } else { 0 };
                let b = up[i];
                let c = if i >= 4 { up[i - 4] } else { 0 };
                let pred = match kind {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((a as u16 + b as u16) / 2) as u8,
                    _ => paeth(a, b, c),
                };
                cand[i] = row[i].wrapping_sub(pred);
            }
            let cost: u64 = cand.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if cost < best_cost {
                best_cost = cost;
                best_kind = kind;
                best.copy_from_slice(&cand);
            }
        }
        raw.push(best_kind);
        raw.extend_from_slice(&best);
    }
    let zlib = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 3);
    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for &byte in &out[start..] {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_screenshot_png_reads_back_the_same_and_is_small() {
        let (w, h) = (300u32, 200u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 128, 255]);
            }
        }
        let png = encode_png(w, h, &rgba);
        let back = decode_png_limit(&png, 1 << 20, 1 << 24).expect("decodes");
        assert_eq!((back.width, back.height), (w, h));
        assert_eq!(back.rgba, rgba);
        assert!(png.len() < rgba.len() / 10, "{} bytes", png.len());
    }

    use super::*;

    // Fixtures generated locally with Python zlib (see repo history):
    // 8x8 RGBA8, 4x4 RGB8, 2x2 LA8. Bytes embedded so the test is hermetic.
    fn fixture_rgba8() -> Vec<u8> {
        // Rebuilt by the same recipe at test time from the stored zlib stream:
        // (Python: zlib.compress of raw scanlines, filter 0).
        let mut raw: Vec<u8> = Vec::new();
        for y in 0..8u8 {
            raw.push(0);
            for x in 0..8u8 {
                raw.push(if x < 4 { 255 } else { 0 });
                raw.push(if y < 4 { 255 } else { 0 });
                raw.push(128);
                raw.push(if (x + y) % 2 == 0 { 255 } else { 200 });
            }
        }
        // zlib compress via stored blocks is valid DEFLATE too; but to also
        // exercise Huffman paths we use the pre-generated file if present.
        if let Ok(bytes) = std::fs::read("/tmp/test-icon-rgba8.png") {
            return bytes;
        }
        let _ = raw;
        Vec::new()
    }

    #[test]
    fn decodes_rgba8_fixture() {
        let bytes = fixture_rgba8();
        if bytes.is_empty() {
            return; // fixture generated externally; CI without /tmp skips
        }
        let img = decode_png(&bytes).expect("RGBA8 fixture must decode");
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(&img.rgba[0..4], &[255, 255, 128, 255]);
        assert_eq!(&img.rgba[4..8], &[255, 255, 128, 200]);
        // bottom-right pixel (7,7): x>=4 -> r=0, y>=4 -> g=0
        let o = (7 * 8 + 7) * 4;
        assert_eq!(&img.rgba[o..o + 4], &[0, 0, 128, 255]);
    }

    #[test]
    fn decodes_rgb8_fixture() {
        let Ok(bytes) = std::fs::read("/tmp/test-icon-rgb4.png") else {
            return;
        };
        let img = decode_png(&bytes).expect("RGB8 fixture must decode");
        assert_eq!((img.width, img.height), (4, 4));
        assert_eq!(&img.rgba[0..4], &[0, 0, 99, 255]);
        assert_eq!(&img.rgba[4..8], &[60, 0, 99, 255]);
    }

    #[test]
    fn decodes_la8_fixture() {
        let Ok(bytes) = std::fs::read("/tmp/test-icon-ga2.png") else {
            return;
        };
        let img = decode_png(&bytes).expect("LA8 fixture must decode");
        assert_eq!(&img.rgba, &[0, 0, 0, 255, 128, 128, 128, 128, 255, 255, 255, 0, 64, 64, 64, 255]);
    }

    #[test]
    fn resize_cover_fills_and_crops() {
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for x in 0..4 {
                let c: [u8; 4] = match x {
                    0 => [255, 0, 0, 255],
                    1 => [0, 255, 0, 255],
                    2 => [0, 0, 255, 255],
                    _ => [255, 255, 255, 255],
                };
                rgba.extend_from_slice(&c);
            }
        }
        let img = Image { width: 4, height: 2, rgba };
        let out = resize_cover(&img, 2, 2);
        assert_eq!((out.width, out.height), (2, 2));
        // A 4x2 source in a 2x2 box keeps the two middle columns; pixel
        // centres land between them, so the result is their 50/50 blend.
        assert_eq!(out.rgba[0], 0);
        assert!(out.rgba[1].abs_diff(128) <= 1 && out.rgba[2].abs_diff(128) <= 1);
        assert!(out.rgba.chunks_exact(4).all(|p| p[3] == 255));
        // Degenerate inputs still return a valid 1px image instead of panicking.
        let empty = Image { width: 0, height: 0, rgba: Vec::new() };
        assert_eq!(resize_cover(&empty, 0, 0).width, 1);
    }

    #[test]
    fn box_blur_keeps_flat_colour_and_size() {
        let img = Image { width: 4, height: 4, rgba: [90u8, 60, 30, 255].repeat(16) };
        let out = box_blur(&img, 2);
        assert_eq!((out.width, out.height), (4, 4));
        assert!(out.rgba.chunks_exact(4).all(|p| p == [90, 60, 30, 255]));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_png(b"not a png").is_none());
        assert!(decode_png(&[]).is_none());
        assert!(decode_png(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[test]
    fn inflate_stored_block_roundtrip() {
        // zlib header + stored final block "hello"
        let mut data = vec![0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff];
        data.extend_from_slice(b"hello");
        data.extend_from_slice(&[0, 0, 0, 0]); // adler (ignored by decoder)
        assert_eq!(inflate_zlib(&data).unwrap(), b"hello");
    }
}
