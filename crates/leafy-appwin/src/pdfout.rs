//! Writing PDF: text with its own fonts inside, shapes and pictures. Points
//! from the top left, as everywhere else here.

use crate::office::{font_path, Face};
use leafy_core::Color;
use leafy_render::png;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

// ---------------------------------------------------------------- fonts

fn u16_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize)
}

fn u32_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// A TrueType file: which glyph a letter is, how wide, and a copy with only
/// the glyphs used.
pub struct Ttf {
    data: Vec<u8>,
    tables: BTreeMap<[u8; 4], (usize, usize)>,
    map: HashMap<char, u16>,
    pub em: f32,
}

impl Ttf {
    pub fn new(data: Vec<u8>) -> Option<Ttf> {
        if !matches!(u32_at(&data, 0), 0x10000 | 0x7472_7565) {
            return None;
        }
        let mut tables = BTreeMap::new();
        for i in 0..u16_at(&data, 4) {
            let at = 12 + 16 * i;
            let (from, len) = (u32_at(&data, at + 8), u32_at(&data, at + 12));
            data.get(from..from.checked_add(len)?)?;
            tables.insert(data.get(at..at + 4)?.try_into().ok()?, (from, len));
        }
        let mut f = Ttf { em: 1000.0, data, tables, map: HashMap::new() };
        f.em = (u16_at(f.table(b"head")?, 18) as f32).max(1.0);
        f.table(b"glyf")?;
        let cmap = f.table(b"cmap")?;
        let mut map = HashMap::new();
        for i in 0..u16_at(cmap, 2) {
            let t = cmap.get(u32_at(cmap, 4 + 8 * i + 4)..)?;
            match u16_at(t, 0) {
                4 => {
                    let n = u16_at(t, 6) / 2;
                    for s in 0..n {
                        let (end, start) = (u16_at(t, 14 + 2 * s), u16_at(t, 16 + 2 * (n + s)));
                        let (delta, off) = (u16_at(t, 16 + 2 * (2 * n + s)), u16_at(t, 16 + 2 * (3 * n + s)));
                        for c in start..=end.min(0xfffe) {
                            let g = if off == 0 { c + delta } else {
                                match u16_at(t, 16 + 2 * (3 * n + s) + off + 2 * (c - start)) { 0 => 0, g => g + delta }
                            } & 0xffff;
                            if let Some(c) = char::from_u32(c as u32).filter(|_| g > 0) {
                                map.entry(c).or_insert(g as u16);
                            }
                        }
                    }
                }
                12 => {
                    for s in 0..u32_at(t, 12).min(100_000) {
                        let at = 16 + 12 * s;
                        let (a, b, g) = (u32_at(t, at), u32_at(t, at + 4), u32_at(t, at + 8));
                        for c in a..=b.min(a.saturating_add(0xffff)) {
                            if let Some(ch) = char::from_u32(c as u32) {
                                map.insert(ch, (g + c - a) as u16);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        f.map = map;
        Some(f)
    }
    fn table(&self, name: &[u8; 4]) -> Option<&[u8]> {
        let (a, n) = *self.tables.get(name)?;
        self.data.get(a..a + n)
    }
    pub fn glyph(&self, c: char) -> u16 {
        self.map.get(&c).copied().unwrap_or(0)
    }
    /// Of the em.
    pub fn width(&self, g: u16) -> f32 {
        let n = self.table(b"hhea").map_or(1, |t| u16_at(t, 34)).max(1);
        self.table(b"hmtx").map_or(0.0, |t| u16_at(t, 4 * (g as usize).min(n - 1)) as f32 / self.em)
    }
    fn outline(&self, g: u16) -> &[u8] {
        let (Some(loca), Some(glyf)) = (self.table(b"loca"), self.table(b"glyf")) else { return &[] };
        let long = self.table(b"head").is_some_and(|h| u16_at(h, 50) == 1);
        let at = |i: usize| if long { u32_at(loca, 4 * i) } else { 2 * u16_at(loca, 2 * i) };
        glyf.get(at(g as usize)..at(g as usize + 1)).unwrap_or(&[])
    }
    /// The letter as curves, in ems, y upwards from the line it stands on.
    pub fn shape(&self, g: u16) -> Vec<Seg> {
        let mut out = Vec::new();
        self.trace(g, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut out);
        out
    }

    fn trace(&self, g: u16, m: [f32; 6], deep: u32, out: &mut Vec<Seg>) {
        let o = self.outline(g);
        let int = |i: usize| u16_at(o, i) as u16 as i16;
        if o.len() < 10 || deep > 5 {
            return;
        }
        let f2 = |i: usize| int(i) as f32 / 16384.0;
        if int(0) < 0 {
            let mut i = 10;
            loop {
                let (flags, part) = (u16_at(o, i), u16_at(o, i + 2) as u16);
                i += 4;
                let (dx, dy) = if flags & 1 != 0 { (int(i) as f32, int(i + 2) as f32) } else { (*o.get(i).unwrap_or(&0) as i8 as f32, *o.get(i + 1).unwrap_or(&0) as i8 as f32) };
                i += if flags & 1 != 0 { 4 } else { 2 };
                let mut k = [1.0, 0.0, 0.0, 1.0];
                if flags & 8 != 0 {
                    (k[0], k[3], i) = (f2(i), f2(i), i + 2);
                } else if flags & 0x40 != 0 {
                    (k[0], k[3], i) = (f2(i), f2(i + 2), i + 4);
                } else if flags & 0x80 != 0 {
                    (k, i) = ([f2(i), f2(i + 2), f2(i + 4), f2(i + 6)], i + 8);
                }
                let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
                let to = [m[0] * k[0] + m[2] * k[1], m[1] * k[0] + m[3] * k[1], m[0] * k[2] + m[2] * k[3], m[1] * k[2] + m[3] * k[3], m[0] * dx + m[2] * dy + m[4], m[1] * dx + m[3] * dy + m[5]];
                self.trace(part, to, deep + 1, out);
                if flags & 0x20 == 0 || i >= o.len() {
                    return;
                }
            }
        }
        let rings = int(0) as usize;
        let ends: Vec<usize> = (0..rings).map(|i| u16_at(o, 10 + 2 * i)).collect();
        let count = ends.last().map_or(0, |e| e + 1);
        let mut i = 12 + 2 * rings + u16_at(o, 10 + 2 * rings);
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let Some(f) = o.get(i).copied() else { return };
            i += 1;
            let mut n = 1;
            if f & 8 != 0 {
                n += *o.get(i).unwrap_or(&0) as usize;
                i += 1;
            }
            flags.extend(std::iter::repeat_n(f, n));
        }
        flags.truncate(count);
        let mut axis = |short: u8, same: u8| -> Vec<f32> {
            let mut v = 0i32;
            flags.iter().map(|f| {
                if f & short != 0 {
                    let d = *o.get(i).unwrap_or(&0) as i32;
                    i += 1;
                    v += if f & same != 0 { d } else { -d };
                } else if f & same == 0 {
                    v += u16_at(o, i) as u16 as i16 as i32;
                    i += 2;
                }
                v as f32
            }).collect()
        };
        let (xs, ys) = (axis(2, 16), axis(4, 32));
        let e = self.em;
        let at = |k: usize| (((m[0] * xs[k] + m[2] * ys[k] + m[4]) / e, (m[1] * xs[k] + m[3] * ys[k] + m[5]) / e), flags[k] & 1 != 0);
        let mut from = 0;
        for end in ends {
            let n = (end + 1).saturating_sub(from);
            if n < 2 {
                from = end + 1;
                continue;
            }
            let p = |k: usize| at(from + k % n);
            let half = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
            // Begin on the curve, even when no point says where that is.
            let (start, first) = match (0..n).find(|k| p(*k).1) { Some(k) => (p(k).0, k), None => (half(p(0).0, p(n - 1).0), n - 1) };
            out.push(Seg::Move(start.0, start.1));
            let mut pen = start;
            let mut ctrl: Option<(f32, f32)> = None;
            let quad = |pen: &mut (f32, f32), c: (f32, f32), q: (f32, f32), out: &mut Vec<Seg>| {
                let k = |a: f32, b: f32| a + (b - a) * 2.0 / 3.0;
                out.push(Seg::Curve(k(pen.0, c.0), k(pen.1, c.1), k(q.0, c.0), k(q.1, c.1), q.0, q.1));
                *pen = q;
            };
            for k in 1..=n {
                let (q, on) = if k == n { (start, true) } else { p(first + k) };
                match (ctrl, on) {
                    (None, true) => { out.push(Seg::Line(q.0, q.1)); pen = q; }
                    (None, false) => ctrl = Some(q),
                    (Some(c), true) => { quad(&mut pen, c, q, out); ctrl = None; }
                    (Some(c), false) => { quad(&mut pen, c, half(c, q), out); ctrl = Some(q); }
                }
            }
            out.push(Seg::Close);
            from = end + 1;
        }
    }

    /// The file with empty shapes for everything not in `used`.
    pub fn only(&self, used: &BTreeSet<u16>) -> Vec<u8> {
        // Letters made of others (é = e + ´) need those too.
        let mut all = used.clone();
        all.insert(0);
        let mut todo: Vec<u16> = all.iter().copied().collect();
        while let Some(g) = todo.pop() {
            let o = self.outline(g);
            if o.len() < 10 || u16_at(o, 0) < 0x8000 {
                continue;
            }
            let mut i = 10;
            loop {
                let (flags, part) = (u16_at(o, i), u16_at(o, i + 2) as u16);
                if all.insert(part) {
                    todo.push(part);
                }
                i += 4 + if flags & 1 != 0 { 4 } else { 2 } + if flags & 8 != 0 { 2 } else if flags & 0x40 != 0 { 4 } else if flags & 0x80 != 0 { 8 } else { 0 };
                if flags & 0x20 == 0 || i >= o.len() {
                    break;
                }
            }
        }
        let count = self.table(b"maxp").map_or(0, |t| u16_at(t, 4));
        let (mut glyf, mut loca) = (Vec::new(), Vec::new());
        for g in 0..count {
            loca.extend((glyf.len() as u32).to_be_bytes());
            if all.contains(&(g as u16)) {
                glyf.extend(self.outline(g as u16));
                glyf.resize(glyf.len().next_multiple_of(4), 0);
            }
        }
        loca.extend((glyf.len() as u32).to_be_bytes());
        let mut head = self.table(b"head").unwrap_or(&[]).to_vec();
        if head.len() > 51 {
            head[51] = 1;
        }
        let mut parts: Vec<([u8; 4], Vec<u8>)> = Vec::new();
        for name in [b"cvt ", b"fpgm", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"prep"] {
            let d = match name {
                b"glyf" => std::mem::take(&mut glyf),
                b"loca" => std::mem::take(&mut loca),
                b"head" => head.clone(),
                n => self.table(n).unwrap_or(&[]).to_vec(),
            };
            if !d.is_empty() {
                parts.push((*name, d));
            }
        }
        let mut out = vec![0, 1, 0, 0];
        for v in [parts.len() as u16, 128, 3, (parts.len() as u16 * 16).saturating_sub(128)] {
            out.extend(v.to_be_bytes());
        }
        let mut at = 12 + 16 * parts.len();
        for (name, d) in &parts {
            let sum = d.chunks(4).fold(0u32, |s, c| s.wrapping_add((0..4).fold(0, |v, i| v << 8 | *c.get(i).unwrap_or(&0) as u32)));
            out.extend(name);
            for v in [sum, at as u32, d.len() as u32] {
                out.extend(v.to_be_bytes());
            }
            at += d.len().next_multiple_of(4);
        }
        for (_, d) in parts {
            out.extend(&d);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }
}

// ---------------------------------------------------------------- the file

pub type FontKey = (Face, bool, bool);

struct Font {
    ttf: Ttf,
    used: BTreeMap<u16, char>,
}

/// One bit of a path; curves have two handles.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Curve(f32, f32, f32, f32, f32, f32),
    Close,
}

struct Pic {
    dict: String,
    data: Vec<u8>,
    mask: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct Pdf {
    pages: Vec<(f32, f32, String)>,
    fonts: Vec<(FontKey, Option<Font>)>,
    pics: Vec<Pic>,
    alphas: BTreeSet<u8>,
    shades: Vec<String>,
    /// Overlapping rings make holes.
    pub even: bool,
}

fn n(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn rgb(c: Color) -> String {
    format!("{} {} {}", n(c.r as f32 / 255.0), n(c.g as f32 / 255.0), n(c.b as f32 / 255.0))
}

/// Packed, with the header and the sum PDF wants around it.
pub fn zlib(d: &[u8]) -> Vec<u8> {
    let (mut a, mut b) = (1u32, 0u32);
    for part in d.chunks(5000) {
        for v in part {
            a += *v as u32;
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    [&[0x78, 0x9c][..], &png::deflate(d), &(b << 16 | a).to_be_bytes()].concat()
}

impl Pdf {
    pub fn page(&mut self, w: f32, h: f32) {
        self.pages.push((w, h, String::new()));
    }

    fn put(&mut self, s: String) {
        if let Some(p) = self.pages.last_mut() {
            p.2 += &s;
            p.2.push('\n');
        }
    }

    fn high(&self) -> f32 {
        self.pages.last().map_or(0.0, |p| p.1)
    }

    fn alpha(&mut self, a: u8) -> String {
        self.alphas.insert(a);
        format!("/A{a} gs")
    }

    /// Everything until `end` is turned by `deg` about `mid`.
    pub fn turned(&mut self, mid: (f32, f32), deg: f32) {
        let (x, y) = (mid.0, self.high() - mid.1);
        let (s, c) = (-deg).to_radians().sin_cos();
        self.put(format!("q {} {} {} {} {} {} cm", n(c), n(s), n(-s), n(c), n(x - c * x + s * y), n(y - s * x - c * y)));
    }
    pub fn end(&mut self) {
        self.put("Q".into());
    }

    pub fn text(&mut self, x: f32, base: f32, key: FontKey, size: f32, ink: Color, s: &str) {
        let i = self.fonts.iter().position(|f| f.0 == key).unwrap_or_else(|| {
            let ttf = font_path(key.0, key.1, key.2).and_then(|p| std::fs::read(p).ok()).and_then(Ttf::new);
            self.fonts.push((key, ttf.map(|ttf| Font { ttf, used: BTreeMap::new() })));
            self.fonts.len() - 1
        });
        let y = self.high() - base;
        let words = match self.fonts[i].1.as_mut() {
            Some(f) => {
                let mut hex = String::from("<");
                for c in s.chars() {
                    let g = f.ttf.glyph(c);
                    f.used.entry(g).or_insert(c);
                    let _ = write!(hex, "{g:04X}");
                }
                hex + ">"
            }
            // No font to put in: one every reader has, Latin letters only.
            None => format!("({})", s.chars().map(|c| if c.is_ascii() && !"()\\".contains(c) { c } else { '?' }).collect::<String>()),
        };
        let a = self.alpha(ink.a);
        self.put(format!("q {a} BT /F{i} {} Tf {} rg {} {} Td {words} Tj ET Q", n(size), rgb(ink), n(x), n(y)));
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.path(&[Seg::Move(x, y), Seg::Line(x + w, y), Seg::Line(x + w, y + h), Seg::Line(x, y + h), Seg::Close], Some(c), None);
    }

    pub fn path(&mut self, segs: &[Seg], fill: Option<Color>, line: Option<(Color, f32)>) {
        let s = format!("1 j 1 J\n{}", Self::segs(segs, self.high()));
        if let Some(c) = fill {
            let a = self.alpha(c.a);
            self.put(format!("q {a} {} rg {s} f{} Q", rgb(c), if self.even { "*" } else { "" }));
        }
        if let Some((c, w)) = line {
            let a = self.alpha(c.a);
            self.put(format!("q {a} {} RG {} w {s} S Q", rgb(c), n(w)));
        }
    }

    fn segs(segs: &[Seg], h: f32) -> String {
        let mut s = String::new();
        for g in segs {
            let _ = match *g {
                Seg::Move(x, y) => writeln!(s, "{} {} m", n(x), n(h - y)),
                Seg::Line(x, y) => writeln!(s, "{} {} l", n(x), n(h - y)),
                Seg::Curve(a, b, c, d, x, y) => writeln!(s, "{} {} {} {} {} {} c", n(a), n(h - b), n(c), n(h - d), n(x), n(h - y)),
                Seg::Close => writeln!(s, "h"),
            };
        }
        s
    }

    /// The path filled from colour `a` at one point to `b` at the other.
    pub fn shade(&mut self, segs: &[Seg], from: (f32, f32), to: (f32, f32), a: Color, b: Color) {
        let h = self.high();
        self.shades.push(format!("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{} {} {} {}] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /N 1 /C0 [{}] /C1 [{}] >> >>", n(from.0), n(h - from.1), n(to.0), n(h - to.1), rgb(a), rgb(b)));
        let gs = self.alpha(((a.a as u16 + b.a as u16) / 2) as u8);
        let s = Self::segs(segs, h);
        let i = self.shades.len() - 1;
        self.put(format!("q {gs} {s} W{} n /S{i} sh Q", if self.even { "*" } else { "" }));
    }

    /// A picture to `place` more than once.
    pub fn picture(&mut self, data: &[u8]) -> Option<usize> {
        let pic = if let Some((w, h, parts)) = jpeg_size(data) {
            let space = match parts { 1 => "DeviceGray", 3 => "DeviceRGB", _ => "DeviceCMYK /Decode [1 0 1 0 1 0 1 0]" };
            Pic { dict: format!("/Width {w} /Height {h} /ColorSpace /{space} /Filter /DCTDecode"), data: data.to_vec(), mask: None }
        } else {
            let i = png::decode_png(data)?;
            return Some(self.pixels(&i));
        };
        self.pics.push(pic);
        Some(self.pics.len() - 1)
    }

    pub fn pixels(&mut self, i: &png::Image) -> usize {
        let rgb: Vec<u8> = i.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mask: Vec<u8> = i.rgba.chunks_exact(4).map(|p| p[3]).collect();
        self.pics.push(Pic { dict: format!("/Width {} /Height {} /ColorSpace /DeviceRGB /Filter /FlateDecode", i.width, i.height), data: zlib(&rgb), mask: mask.iter().any(|a| *a < 255).then(|| zlib(&mask)) });
        self.pics.len() - 1
    }

    pub fn place(&mut self, pic: usize, x: f32, y: f32, w: f32, h: f32, alpha: u8) {
        let y = self.high() - y - h;
        let a = self.alpha(alpha);
        self.put(format!("q {a} {} 0 0 {} {} {} cm /P{pic} Do Q", n(w), n(h), n(x), n(y)));
    }

    /// Pages as (width, height, content), and what `/Resources` they share;
    /// objects are numbered from `first`.
    pub fn parts(self, first: usize) -> (Vec<(f32, f32, String)>, String, Vec<Vec<u8>>) {
        let mut objs: Vec<Vec<u8>> = Vec::new();
        let stream = |dict: &str, data: &[u8]| [format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat();
        let mut res = String::from("<< /Font << ");
        for (i, (key, f)) in self.fonts.iter().enumerate() {
            let at = first + objs.len();
            let _ = write!(res, "/F{i} {at} 0 R ");
            let Some(f) = f else {
                objs.push(format!("<< /Type /Font /Subtype /Type1 /BaseFont /{} >>", if key.1 { "Helvetica-Bold" } else { "Helvetica" }).into_bytes());
                continue;
            };
            let name = format!("LEAFY{}+{}{}{}", (b'A' + i as u8 % 26) as char, key.0.name().replace(' ', ""), if key.1 { "Bold" } else { "" }, if key.2 { "Italic" } else { "" });
            let widths: String = f.used.keys().map(|g| format!("{g} [{}] ", n(f.ttf.width(*g) * 1000.0))).collect();
            let file = f.ttf.only(&f.used.keys().copied().collect());
            let mut chars = String::new();
            let pairs: Vec<_> = f.used.iter().collect();
            for part in pairs.chunks(100) {
                let _ = writeln!(chars, "{} beginbfchar", part.len());
                for (g, c) in part {
                    let u: String = c.encode_utf16(&mut [0; 2]).iter().map(|v| format!("{v:04X}")).collect();
                    let _ = writeln!(chars, "<{g:04X}> <{u}>");
                }
                chars += "endbfchar\n";
            }
            let cmap = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /X def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n{chars}endcmap CMapName currentdict /CMap defineresource pop end end");
            let hhea = |i| f.ttf.table(b"hhea").map_or(0.0, |t| u16_at(t, i) as i16 as f32 / f.ttf.em * 1000.0);
            objs.push(format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>", at + 1, at + 4).into_bytes());
            objs.push(format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /CIDToGIDMap /Identity /DW 0 /W [{widths}] /FontDescriptor {} 0 R >>", at + 2).into_bytes());
            objs.push(format!("<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>", if key.2 { -12 } else { 0 }, n(hhea(4)), n(hhea(6)), at + 3).into_bytes());
            objs.push(stream(&format!("/Filter /FlateDecode /Length1 {}", file.len()), &zlib(&file)));
            objs.push(stream("/Filter /FlateDecode", &zlib(cmap.as_bytes())));
        }
        res += ">> /XObject << ";
        for (i, p) in self.pics.iter().enumerate() {
            let at = first + objs.len();
            let _ = write!(res, "/P{i} {at} 0 R ");
            let mask = p.mask.as_ref().map_or(String::new(), |_| format!("/SMask {} 0 R", at + 1));
            objs.push(stream(&format!("/Type /XObject /Subtype /Image /BitsPerComponent 8 {} {mask}", p.dict), &p.data));
            if let Some(m) = &p.mask {
                let size = p.dict.split(" /ColorSpace").next().unwrap_or("");
                objs.push(stream(&format!("/Type /XObject /Subtype /Image /BitsPerComponent 8 {size} /ColorSpace /DeviceGray /Filter /FlateDecode"), m));
            }
        }
        res += ">> /Shading << ";
        for (i, s) in self.shades.iter().enumerate() {
            let _ = write!(res, "/S{i} {s} ");
        }
        res += ">> /ExtGState << ";
        for a in &self.alphas {
            let v = n(*a as f32 / 255.0);
            let _ = write!(res, "/A{a} << /ca {v} /CA {v} >> ");
        }
        (self.pages, res + ">> >>", objs)
    }

    pub fn save(self) -> Vec<u8> {
        // 1 catalogue, 2 page tree, 3 what pages share, then the rest.
        let (pages, res, objs) = self.parts(4);
        let first = 4 + objs.len();
        let mut all: Vec<Vec<u8>> = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), Vec::new(), res.into_bytes()];
        all.extend(objs);
        let kids: String = (0..pages.len()).map(|i| format!("{} 0 R ", first + 2 * i)).collect();
        all[1] = format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).into_bytes();
        for (i, (w, h, s)) in pages.iter().enumerate() {
            all.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources 3 0 R /Contents {} 0 R >>", n(*w), n(*h), first + 2 * i + 1).into_bytes());
            let data = zlib(s.as_bytes());
            all.push([format!("<< /Filter /FlateDecode /Length {} >>\nstream\n", data.len()).as_bytes(), &data, b"\nendstream"].concat());
        }
        file(&all, 1)
    }
}

/// A whole file of objects 1, 2, 3…
pub fn file(objs: &[Vec<u8>], root: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for (i, o) in objs.iter().enumerate() {
        let _ = write!(table, "{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    out.extend(format!("{table}trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{at}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

/// Width, height and the number of colour parts.
pub fn jpeg_size(d: &[u8]) -> Option<(usize, usize, u8)> {
    if !d.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while i + 9 < d.len() {
        if d[i] != 0xff {
            i += 1;
            continue;
        }
        match d[i + 1] {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return Some((u16_at(d, i + 7), u16_at(d, i + 5), d[i + 9])),
            0xff => i += 1,
            0x01 | 0xd0..=0xd8 => i += 2,
            _ => i += 2 + u16_at(d, i + 2),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_its_words_and_only_their_letters() {
        let mut p = Pdf::default();
        p.page(595.0, 842.0);
        p.text(72.0, 100.0, (Face::Sans, false, false), 12.0, Color::BLACK, "Zażółć gęślą jaźń");
        p.rect(72.0, 120.0, 50.0, 20.0, Color::rgba(200, 0, 0, 128));
        p.turned((100.0, 200.0), 30.0);
        p.path(&[Seg::Move(0.0, 0.0), Seg::Curve(10.0, 0.0, 20.0, 10.0, 20.0, 20.0)], None, Some((Color::BLACK, 2.0)));
        p.end();
        let i = p.pixels(&png::Image { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 255, 0, 80] });
        p.place(i, 10.0, 10.0, 40.0, 20.0, 255);
        let out = p.save();
        assert!(out.starts_with(b"%PDF") && out.len() < 60_000, "{}", out.len());
        if crate::kit::has("pdftotext") && font_path(Face::Sans, false, false).is_some() {
            let f = std::env::temp_dir().join(format!("leafy-pdf-{}.pdf", std::process::id()));
            std::fs::write(&f, &out).unwrap();
            let t = crate::kit::capture(std::process::Command::new("pdftotext").arg(&f).arg("-"), 10).unwrap_or_default();
            if std::env::var_os("KEEP").is_none() { let _ = std::fs::remove_file(&f); }
            assert_eq!(t.trim(), "Zażółć gęślą jaźń");
        }
    }

    #[test]
    fn jpeg_headers_are_read() {
        let d = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc2, 0, 17, 8, 0, 9, 0, 16, 3, 0, 0];
        assert_eq!(jpeg_size(&d), Some((16, 9, 3)));
    }
}
