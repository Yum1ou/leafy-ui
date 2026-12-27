//! SVG in and out of shapes. Ours come back as they were; others' drawings
//! as paths, words and pictures.

use crate::canvas::{flat, moved, Fill, Form, Pixels, Shape, Store, M, P};
use crate::docs::{Doc, Look, Para};
use crate::office::{escape, Face, Node};
use crate::pdfout::Seg;
use leafy_core::Color;
use leafy_render::TextEngine;
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;

fn n(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn path_data(segs: &[Seg]) -> String {
    let mut s = String::new();
    for g in segs {
        let _ = match *g {
            Seg::Move(x, y) => write!(s, "M{} {}", n(x), n(y)),
            Seg::Line(x, y) => write!(s, "L{} {}", n(x), n(y)),
            Seg::Curve(a, b, c, d, x, y) => write!(s, "C{} {} {} {} {} {}", n(a), n(b), n(c), n(d), n(x), n(y)),
            Seg::Close => write!(s, "Z"),
        };
    }
    s
}

fn paint(name: &str, c: Color) -> String {
    let mut s = format!(" {name}=\"#{}\"", crate::office::hex(c));
    if c.a < 255 {
        let _ = write!(s, " {name}-opacity=\"{}\"", n(c.a as f32 / 255.0));
    }
    s
}

const CODE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(d: &[u8]) -> String {
    let mut s = String::with_capacity(d.len() * 4 / 3 + 4);
    for c in d.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { CODE[(v >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

fn unbase64(s: &str) -> Vec<u8> {
    let (mut v, mut bits, mut out) = (0u32, 0, Vec::with_capacity(s.len() * 3 / 4));
    for k in s.bytes().filter_map(|b| CODE.iter().position(|c| *c == b)) {
        v = v << 6 | k as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((v >> bits) as u8);
        }
    }
    out
}

/// The whole drawing as a file.
pub fn write(shapes: &[Rc<Shape>], size: P, back: Option<Fill>, text: &mut TextEngine) -> String {
    let mut defs = String::new();
    let mut body = String::new();
    let ground = back.map(|f| Rc::new(Shape { w: size.0, h: size.1, fill: Some(f), ..Shape::default() }));
    for (i, s) in ground.iter().chain(shapes).enumerate() {
        let mut look = match s.fill.filter(|_| !s.is_line()) {
            None => " fill=\"none\"".to_string(),
            Some(Fill { a, b: None, .. }) => paint("fill", a),
            Some(Fill { a, b: Some(b), angle }) => {
                let (p, q) = crate::canvas::shade(s, angle);
                let stop = |at: u8, c: Color| format!("<stop offset=\"{at}\" stop-color=\"#{}\" stop-opacity=\"{}\"/>", crate::office::hex(c), n(c.a as f32 / 255.0));
                let _ = write!(defs, "<linearGradient id=\"g{i}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{}{}</linearGradient>", n(p.0), n(p.1), n(q.0), n(q.1), stop(0, a), stop(1, b));
                format!(" fill=\"url(#g{i})\"")
            }
        };
        if s.even {
            look += " fill-rule=\"evenodd\"";
        }
        if let Some(c) = s.line {
            look += &format!("{} stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"", paint("stroke", c), n(s.thick));
        }
        if s.turn != 0.0 {
            look += &format!(" transform=\"rotate({} {} {})\"", n(s.turn), n(s.mid().0), n(s.mid().1));
        }
        if s.group > 0 {
            look += &format!(" data-group=\"{}\"", s.group);
        }
        let place = format!("x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", n(s.x), n(s.y), n(s.w), n(s.h));
        body += &match &s.form {
            Form::Rect(r) => format!("<rect {place}{}{look}/>\n", if *r > 0.0 { format!(" rx=\"{}\"", n(r * s.w.min(s.h))) } else { String::new() }),
            Form::Ellipse => format!("<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"{look}/>\n", n(s.mid().0), n(s.mid().1), n(s.w * 0.5), n(s.h * 0.5)),
            Form::Picture(p) => format!("<image {place} preserveAspectRatio=\"none\"{look} href=\"data:image/{};base64,{}\"/>\n", if p.0.starts_with(&[0xff, 0xd8]) { "jpeg" } else { "png" }, base64(&p.0)),
            Form::Line(false, ..) => format!("<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{look}/>\n", n(s.ends().0 .0), n(s.ends().0 .1), n(s.ends().1 .0), n(s.ends().1 .1)),
            _ => format!("<path d=\"{}\"{look}/>\n", path_data(&s.outline())),
        };
        let Some((d, pages, dy)) = s.pages(text).filter(|p| p.0.end() != (0, 0)) else { continue };
        let turned = if s.turn != 0.0 { format!(" transform=\"rotate({} {} {})\"", n(s.turn), n(s.mid().0), n(s.mid().1)) } else { String::new() };
        let _ = write!(body, "<g data-box=\"{} {} {} {}\" data-anchor=\"{}\"{turned}>", n(s.x), n(s.y), n(s.w), n(s.h), s.anchor);
        for (k, l) in pages.lines.iter().enumerate() {
            let (x0, _) = pages.start(&d, k);
            let base = s.y + dy + l.y + l.line().base;
            let _ = write!(body, "<text xml:space=\"preserve\" y=\"{}\" data-p=\"{}\" data-align=\"{}\" data-list=\"{}\">", n(base), l.para, d.paras[l.para].align, d.paras[l.para].list as u8);
            // (The space a line broke at belongs to it as well.)
            let next = pages.lines.get(k + 1).filter(|m| m.para == l.para).map(|m| m.line().range.start);
            for (j, q) in l.line().pieces.iter().enumerate() {
                let end = next.filter(|_| j + 1 == l.line().pieces.len()).unwrap_or(q.range.end);
                let k2 = q.look;
                let x = s.x + x0 + pages.x_of(&d, text, k, q.range.start);
                let deco = match (k2.under, k2.strike) { (true, true) => " text-decoration=\"underline line-through\"", (true, _) => " text-decoration=\"underline\"", (_, true) => " text-decoration=\"line-through\"", _ => "" };
                let _ = write!(body, "<tspan x=\"{}\" font-family=\"{}\" font-size=\"{}\"{}{}{deco}{}>{}</tspan>", n(x), k2.face.name(), n(k2.size), if k2.bold { " font-weight=\"bold\"" } else { "" }, if k2.italic { " font-style=\"italic\"" } else { "" }, k2.ink.map(|c| paint("fill", c)).unwrap_or_default(), escape(&d.paras[l.para].text[q.range.start..end]));
            }
            body += "</text>";
        }
        body += "</g>\n";
    }
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">\n<defs>{defs}</defs>\n{body}</svg>\n", n(size.0), n(size.1))
}

// ---------------------------------------------------------------- reading

/// The numbers in `s`, however they are divided ("1-2.5.3e1").
fn numbers(s: &str) -> Vec<f32> {
    let b = s.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    while i < b.len() {
        let start = i;
        if matches!(b[i], b'+' | b'-') {
            i += 1;
        }
        let (mut dot, mut digit) = (false, false);
        while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && !dot)) {
            dot |= b[i] == b'.';
            digit |= b[i] != b'.';
            i += 1;
        }
        if digit && i + 1 < b.len() && matches!(b[i], b'e' | b'E') && (b[i + 1].is_ascii_digit() || (matches!(b[i + 1], b'+' | b'-') && b.get(i + 2).is_some_and(u8::is_ascii_digit))) {
            i += 2;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        if digit {
            out.push(s[start..i].parse().unwrap_or(0.0));
        } else {
            i = start + 1;
            while !s.is_char_boundary(i) {
                i += 1;
            }
        }
    }
    out
}

/// An arc as curves (the way the SVG standard describes).
fn arc(out: &mut Vec<Seg>, from: P, v: [f32; 5], to: P) {
    let [mut rx, mut ry, turn, large, sweep] = v;
    (rx, ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 || from == to {
        return out.push(Seg::Line(to.0, to.1));
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    let (dx, dy) = ((from.0 - to.0) * 0.5, (from.1 - to.1) * 0.5);
    let (x, y) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let k = (x / rx).powi(2) + (y / ry).powi(2);
    if k > 1.0 {
        (rx, ry) = (rx * k.sqrt(), ry * k.sqrt());
    }
    let (a, b) = ((rx * y).powi(2), (ry * x).powi(2));
    let mut q = ((rx * ry).powi(2) - a - b).max(0.0) / (a + b).max(1e-12);
    q = q.sqrt() * if (large != 0.0) == (sweep != 0.0) { -1.0 } else { 1.0 };
    let (cx, cy) = (q * rx * y / ry, -q * ry * x / rx);
    let a0 = ((y - cy) / ry).atan2((x - cx) / rx);
    let mut da = ((-y - cy) / ry).atan2((-x - cx) / rx) - a0;
    if sweep != 0.0 && da < 0.0 {
        da += std::f32::consts::TAU;
    } else if sweep == 0.0 && da > 0.0 {
        da -= std::f32::consts::TAU;
    }
    let (mx, my) = ((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5);
    let m = M([cos * rx, sin * rx, -sin * ry, cos * ry, cos * cx - sin * cy + mx, sin * cx + cos * cy + my]);
    let parts = (da.abs() / std::f32::consts::FRAC_PI_2 - 0.001).ceil().max(1.0) as usize;
    let step = da / parts as f32;
    let h = 4.0 / 3.0 * (step / 4.0).tan();
    for i in 0..parts {
        let (s0, c0) = (a0 + step * i as f32).sin_cos();
        let (s1, c1) = (a0 + step * (i + 1) as f32).sin_cos();
        let (p, q) = (m.at((c0 - h * s0, s0 + h * c0)), m.at((c1 + h * s1, s1 - h * c1)));
        let e = if i + 1 == parts { to } else { m.at((c1, s1)) };
        out.push(Seg::Curve(p.0, p.1, q.0, q.1, e.0, e.1));
    }
}

pub fn read_path(d: &str) -> Vec<Seg> {
    let mut out = Vec::new();
    let (mut pen, mut start) = ((0f32, 0f32), (0f32, 0f32));
    let mut last = pen;
    let mut before = ' ';
    let mut rest = d;
    while let Some(i) = rest.find(|c: char| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        let c = rest.as_bytes()[i] as char;
        rest = &rest[i + 1..];
        let end = rest.find(|c: char| c.is_ascii_alphabetic() && c != 'e' && c != 'E').unwrap_or(rest.len());
        let up = c.to_ascii_uppercase();
        let v = if up == 'A' { arc_numbers(&rest[..end]) } else { numbers(&rest[..end]) };
        let take = match up { 'M' | 'L' | 'T' => 2, 'H' | 'V' => 1, 'C' => 6, 'S' | 'Q' => 4, 'A' => 7, _ => 0 };
        if up == 'Z' {
            out.push(Seg::Close);
            pen = start;
            before = 'Z';
            continue;
        }
        if take == 0 {
            continue;
        }
        for (k, v) in v.chunks_exact(take).enumerate() {
            let o = if c.is_ascii_lowercase() { pen } else { (0.0, 0.0) };
            let p = |i: usize| (v[i] + o.0, v[i + 1] + o.1);
            let old = last;
            let mirror = |yes: bool| if yes { (2.0 * pen.0 - old.0, 2.0 * pen.1 - old.1) } else { pen };
            let mut curve = |a: P, b: P, e: P, out: &mut Vec<Seg>| { out.push(Seg::Curve(a.0, a.1, b.0, b.1, e.0, e.1)); last = b; };
            let two = |a: P, b: P| (a.0 + (b.0 - a.0) * 2.0 / 3.0, a.1 + (b.1 - a.1) * 2.0 / 3.0);
            let to = match up {
                'M' if k == 0 => {
                    start = p(0);
                    out.push(Seg::Move(start.0, start.1));
                    start
                }
                'H' => (v[0] + o.0, pen.1),
                'V' => (pen.0, v[0] + o.1),
                'C' => { curve(p(0), p(2), p(4), &mut out); p(4) }
                'S' => { let a = mirror(matches!(before, 'C' | 'S')); curve(a, p(0), p(2), &mut out); p(2) }
                'Q' | 'T' => {
                    let (q, e) = if up == 'Q' { (p(0), p(2)) } else { (mirror(matches!(before, 'Q' | 'T')), p(0)) };
                    curve(two(pen, q), two(e, q), e, &mut out);
                    last = q;
                    e
                }
                'A' => { let e = p(5); arc(&mut out, pen, [v[0], v[1], v[2], v[3], v[4]], e); e }
                _ => p(0),
            };
            if matches!(up, 'L' | 'H' | 'V') || (up == 'M' && k > 0) {
                out.push(Seg::Line(to.0, to.1));
            }
            pen = to;
            before = up;
        }
    }
    if !matches!(out.first(), Some(Seg::Move(..))) {
        out.clear();
    }
    out
}

/// An arc's flags may stand without a gap: "0 01.5" is 0, 0, 1, .5 … here
/// the two flags are always one digit.
fn arc_numbers(s: &str) -> Vec<f32> {
    let (mut out, mut rest) = (Vec::new(), s);
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        let end = if matches!(out.len() % 7, 3 | 4) {
            1
        } else {
            let mut dot = false;
            rest.char_indices().skip(1).find(|(i, c)| { let e = rest[..*i].ends_with(['e', 'E']); let stop = !(c.is_ascii_digit() || matches!(c, 'e' | 'E') || (*c == '.' && !dot) || (e && matches!(c, '-' | '+'))); dot |= *c == '.' || rest.starts_with('.'); stop || (*c == '.' && rest[..*i].contains('.')) }).map_or(rest.len(), |(i, _)| i)
        };
        let Some(part) = rest.get(..end) else { return out };
        out.push(part.parse().unwrap_or(0.0));
        rest = &rest[end..];
    }
}

fn transform(s: &str) -> M {
    let mut m = M::NONE;
    for part in s.split(')') {
        let Some((name, v)) = part.split_once('(') else { continue };
        let v = numbers(v);
        let g = |i: usize| v.get(i).copied();
        let a = g(0).unwrap_or(0.0);
        let k = match name.trim_matches(|c: char| c.is_whitespace() || c == ',') {
            "matrix" if v.len() == 6 => M([v[0], v[1], v[2], v[3], v[4], v[5]]),
            "translate" => M::shift(a, g(1).unwrap_or(0.0)),
            "scale" => M::scale(a, g(1).unwrap_or(a)),
            "rotate" => M::turn(a, (g(1).unwrap_or(0.0), g(2).unwrap_or(0.0))),
            "skewX" => M([1.0, 0.0, a.to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewY" => M([1.0, a.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => M::NONE,
        };
        m = m.after(k);
    }
    m
}

fn color(s: &str) -> Option<Color> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let long: String = if h.len() == 3 || h.len() == 4 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
        let c = crate::office::color(long.get(..6)?)?;
        let a = long.get(6..8).and_then(|a| u8::from_str_radix(a, 16).ok()).unwrap_or(255);
        return Some(c.with_alpha(a as f32 / 255.0));
    }
    if s.starts_with("rgb") {
        let v = numbers(s);
        let k = if s.contains('%') { 2.55 } else { 1.0 };
        return Some(Color::rgb((v.first()? * k) as u8, (v.get(1)? * k) as u8, (v.get(2)? * k) as u8).with_alpha(v.get(3).copied().unwrap_or(1.0)));
    }
    let h = match s.to_ascii_lowercase().as_str() {
        "black" | "currentcolor" => "000000",
        "white" => "ffffff",
        "red" => "ff0000",
        "green" => "008000",
        "lime" => "00ff00",
        "blue" => "0000ff",
        "yellow" => "ffff00",
        "orange" => "ffa500",
        "purple" => "800080",
        "pink" => "ffc0cb",
        "brown" => "a52a2a",
        "gray" | "grey" => "808080",
        "lightgray" | "lightgrey" => "d3d3d3",
        "darkgray" | "darkgrey" => "a9a9a9",
        "silver" => "c0c0c0",
        "navy" => "000080",
        "teal" => "008080",
        "cyan" | "aqua" => "00ffff",
        "magenta" | "fuchsia" => "ff00ff",
        "maroon" => "800000",
        "olive" => "808000",
        "gold" => "ffd700",
        "none" | "transparent" => return None,
        _ => "000000",
    };
    crate::office::color(h)
}

/// What children take over.
#[derive(Clone)]
struct Style {
    fill: Option<Fill>,
    line: Option<Color>,
    thick: f32,
    fill_a: f32,
    line_a: f32,
    all: f32,
    even: bool,
    look: Look,
    middle: u8,
    m: M,
}

struct Reading<'a> {
    rules: Vec<(String, String)>,
    shades: HashMap<String, (Fill, P, P)>,
    ids: HashMap<String, &'a Node>,
    out: Vec<Rc<Shape>>,
}

fn props(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split(';').filter_map(|p| p.split_once(':')).map(|(a, b)| (a.trim(), b.trim().trim_end_matches("!important").trim()))
}

impl<'a> Reading<'a> {
    fn style(&self, node: &Node, s: &mut Style) {
        let mut all: Vec<(&str, &str)> = node.attrs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let class = node.attr("class").unwrap_or("");
        for (name, body) in &self.rules {
            if name.strip_prefix('.').is_some_and(|n| class.split_whitespace().any(|c| c == n)) || *name == node.name || name.strip_prefix('#').is_some_and(|n| node.attr("id") == Some(n)) {
                all.extend(props(body));
            }
        }
        all.extend(props(node.attr("style").unwrap_or("")));
        for (k, v) in all {
            let num = || numbers(v).first().copied().map(|x| if v.trim_end().ends_with('%') { x / 100.0 } else { x });
            let ink = |v: &str| if let Some(id) = v.strip_prefix("url(") { self.shades.get(id.split(')').next().unwrap_or("").trim_matches(['#', '"', '\''])).map(|g| g.0) } else { color(v).map(Fill::from) };
            match k {
                "fill" if v != "inherit" => s.fill = ink(v),
                "stroke" if v != "inherit" => s.line = ink(v).map(|f| f.a),
                "stroke-width" => s.thick = num().unwrap_or(1.0),
                "fill-opacity" => s.fill_a = num().unwrap_or(1.0),
                "stroke-opacity" => s.line_a = num().unwrap_or(1.0),
                "opacity" => s.all *= num().unwrap_or(1.0),
                "fill-rule" => s.even = v == "evenodd",
                "font-size" => s.look.size = num().unwrap_or(16.0).clamp(0.5, 2000.0),
                "font-family" => s.look.face = Face::of(v.split(',').next().unwrap_or("").trim_matches(['"', '\'', ' '])),
                "font-weight" => s.look.bold = v.starts_with("bold") || num().is_some_and(|n| n >= 600.0),
                "font-style" => s.look.italic = v == "italic" || v == "oblique",
                "text-decoration" => (s.look.under, s.look.strike) = (v.contains("underline"), v.contains("line-through")),
                "text-anchor" => s.middle = match v { "middle" => 1, "end" => 2, _ => 0 },
                _ => {}
            }
        }
        if let Some(t) = node.attr("transform") {
            s.m = s.m.after(transform(t));
        }
    }

    fn put(&mut self, mut shape: Shape, s: &Style, group: u32) {
        let a = |c: Color, k: f32| c.with_alpha(c.a as f32 / 255.0 * k * s.all);
        shape.fill = s.fill.map(|f| Fill { a: a(f.a, s.fill_a), b: f.b.map(|b| a(b, s.fill_a)), angle: f.angle });
        shape.line = s.line.map(|c| a(c, s.line_a));
        shape.thick = s.thick * s.m.size();
        (shape.even, shape.group) = (s.even, group);
        if shape.fill.is_some() || shape.line.is_some() || matches!(shape.form, Form::Picture(_)) {
            self.out.push(Rc::new(shape));
        }
    }

    fn node(&mut self, node: &'a Node, before: &Style, group: u32, deep: u32) {
        if deep > 60 || self.out.len() > 20_000 {
            return;
        }
        let mut s = before.clone();
        self.style(node, &mut s);
        let group = node.attr("data-group").and_then(|g| g.parse().ok()).unwrap_or(group);
        let f = |k: &str| node.attr(k).and_then(|v| numbers(v).first().copied()).unwrap_or(0.0);
        // Turned but not bent: a rectangle stays one.
        let k = s.m.0;
        let (sx, sy) = (k[0].hypot(k[1]), k[2].hypot(k[3]));
        let straight = (k[0] * k[2] + k[1] * k[3]).abs() < 1e-3 * sx * sy && k[0] * k[3] - k[1] * k[2] > 0.0;
        let boxed = |form: Form, x: f32, y: f32, w: f32, h: f32| {
            let mid = s.m.at((x + w * 0.5, y + h * 0.5));
            let turn = k[1].atan2(k[0]).to_degrees();
            Shape { form, x: mid.0 - w * sx * 0.5, y: mid.1 - h * sy * 0.5, w: w * sx, h: h * sy, turn: if turn.abs() < 0.01 { 0.0 } else { turn }, ..Shape::default() }
        };
        let bent = |b: Shape| { let plain = Shape { turn: 0.0, ..b }; Shape::from_path(&moved(&plain.outline(), s.m)) };
        let whole = |form: Form, x: f32, y: f32, w: f32, h: f32| if straight { boxed(form, x, y, w, h) } else { bent(Shape { form, x, y, w, h, ..Shape::default() }) };
        match node.name.as_str() {
            "g" | "a" | "svg" | "switch" => {
                if let Some(b) = node.attr("data-box") {
                    return self.own_words(node, &numbers(b), &s);
                }
                if node.name == "svg" && deep > 0 {
                    s.m = s.m.after(M::shift(f("x"), f("y")));
                }
                for k in &node.kids {
                    self.node(k, &s, group, deep + 1);
                }
            }
            "use" => {
                let id = node.attr("href").unwrap_or("").trim_start_matches('#');
                if let Some(k) = self.ids.get(id).copied() {
                    s.m = s.m.after(M::shift(f("x"), f("y")));
                    if k.name == "symbol" {
                        for k in &k.kids {
                            self.node(k, &s, group, deep + 10);
                        }
                    } else {
                        self.node(k, &s, group, deep + 10);
                    }
                }
            }
            "rect" => {
                let (w, h) = (f("width"), f("height"));
                let r = f("rx").max(f("ry")) / w.min(h).max(0.001);
                self.put(whole(Form::Rect(r.min(0.5)), f("x"), f("y"), w, h), &s, group);
            }
            "circle" => { let r = f("r"); self.put(whole(Form::Ellipse, f("cx") - r, f("cy") - r, r * 2.0, r * 2.0), &s, group) }
            "ellipse" => { let (a, b) = (f("rx"), f("ry")); self.put(whole(Form::Ellipse, f("cx") - a, f("cy") - b, a * 2.0, b * 2.0), &s, group) }
            "line" => {
                let mut l = Shape { form: Form::Line(false, false, false), ..Shape::default() };
                l.set_ends(s.m.at((f("x1"), f("y1"))), s.m.at((f("x2"), f("y2"))));
                self.put(l, &s, group);
            }
            "polyline" | "polygon" => {
                let v = numbers(node.attr("points").unwrap_or(""));
                let mut segs: Vec<Seg> = v.chunks_exact(2).enumerate().map(|(i, p)| if i == 0 { Seg::Move(p[0], p[1]) } else { Seg::Line(p[0], p[1]) }).collect();
                if node.name == "polygon" {
                    segs.push(Seg::Close);
                }
                self.put(Shape::from_path(&moved(&segs, s.m)), &s, group);
            }
            "path" => {
                let segs = read_path(node.attr("d").unwrap_or(""));
                if !segs.is_empty() {
                    self.put(Shape::from_path(&moved(&segs, s.m)), &s, group);
                }
            }
            "image" => {
                let href = node.attr("href").unwrap_or("");
                if let Some((_, d)) = href.split_once("base64,") {
                    s.fill = None;
                    self.put(boxed(Form::Picture(Pixels(Arc::new(unbase64(d)))), f("x"), f("y"), f("width"), f("height")), &s, group);
                }
            }
            "text" => self.words(node, &s, group),
            _ => {}
        }
    }

    /// Our own box of words: the lines come together again.
    fn own_words(&mut self, node: &Node, b: &[f32], s: &Style) {
        let [x, y, w, h] = b else { return };
        let mut paras: Vec<Para> = Vec::new();
        let mut last = "";
        for l in node.all("text") {
            let p = l.attr("data-p").unwrap_or("");
            let mut base = s.clone();
            (base.fill, base.m) = (None, M::NONE);
            if paras.is_empty() || p != last {
                let list = match l.attr("data-list") { Some("1") => crate::docs::List::Dots, Some("2") => crate::docs::List::Numbers, _ => Default::default() };
                paras.push(Para { align: l.attr("data-align").and_then(|a| a.parse().ok()).unwrap_or(0), list, ..Para::default() });
            }
            last = p;
            let Some(para) = paras.last_mut() else { return };
            for t in l.all("tspan") {
                let mut q = base.clone();
                self.style(t, &mut q);
                let look = Look { ink: q.fill.map(|f| f.a), ..q.look };
                if para.text.is_empty() {
                    para.runs = vec![(0, look)];
                }
                para.insert(para.text.len(), &t.words(), look);
            }
        }
        let anchor = node.attr("data-anchor").and_then(|a| a.parse().ok()).unwrap_or(0);
        let doc = Doc { paras: paras.into_iter().map(Rc::new).collect(), loose: false, ..Doc::default() };
        // The shape it belongs to was just before it.
        if let Some(o) = self.out.last_mut().filter(|o| (o.x - x).abs() + (o.y - y).abs() + (o.w - w).abs() + (o.h - h).abs() < 0.05 && o.text.is_none()) {
            let o = Rc::make_mut(o);
            (o.text, o.anchor) = (Some(doc), anchor);
            return;
        }
        let turn = s.m.0[1].atan2(s.m.0[0]).to_degrees();
        self.out.push(Rc::new(Shape { x: *x, y: *y, w: *w, h: *h, turn: if turn.abs() < 0.01 { 0.0 } else { turn }, text: Some(doc), anchor, ..Shape::default() }));
    }

    fn words(&mut self, node: &Node, s: &Style, group: u32) {
        // Runs of one line, begun anew where a tspan says its own place.
        let place = |n: &Node, k: &str| n.attr(k).and_then(|v| numbers(v).first().copied());
        let mut lines: Vec<(f32, f32, Para)> = vec![(place(node, "x").unwrap_or(0.0), place(node, "y").unwrap_or(0.0), Para::default())];
        fn go(r: &Reading, n: &Node, s: &Style, lines: &mut Vec<(f32, f32, Para)>, place: &dyn Fn(&Node, &str) -> Option<f32>) {
            for k in &n.kids {
                if k.name == "tspan" {
                    let mut q = s.clone();
                    r.style(k, &mut q);
                    let Some((x, y, _)) = lines.last().cloned() else { return };
                    if place(k, "x").is_some() || place(k, "y").is_some() || place(k, "dy").is_some_and(|d| d != 0.0) {
                        lines.push((place(k, "x").unwrap_or(x), place(k, "y").unwrap_or(y) + place(k, "dy").unwrap_or(0.0), Para::default()));
                    }
                    go(r, k, &q, lines, place);
                } else if k.name.is_empty() {
                    let t: String = k.text.split_whitespace().collect::<Vec<_>>().join(" ");
                    let Some((.., p)) = lines.last_mut() else { return };
                    let look = Look { ink: s.fill.map(|f| f.a), ..s.look };
                    let t = if k.text.starts_with(char::is_whitespace) && !p.text.is_empty() { format!(" {t}") } else { t };
                    let t = if k.text.ends_with(char::is_whitespace) && !t.is_empty() { format!("{t} ") } else { t };
                    if p.text.is_empty() {
                        p.runs = vec![(0, look)];
                    }
                    p.insert(p.text.len(), &t, look);
                }
            }
        }
        go(self, node, s, &mut lines, &place);
        let k = s.m.size();
        let turn = s.m.0[1].atan2(s.m.0[0]).to_degrees();
        for (x, y, mut p) in lines.into_iter().filter(|l| !l.2.text.trim().is_empty()) {
            let size = p.runs.iter().map(|r| r.1.size).fold(1.0, f32::max) * k;
            for r in &mut p.runs {
                r.1.size *= k;
            }
            p.align = s.middle;
            let at = s.m.at((x, y));
            // Room enough whatever the font.
            let w = p.text.chars().count() as f32 * size * 0.75 + 20.0;
            let left = match s.middle { 1 => at.0 - w * 0.5, 2 => at.0 - w + crate::canvas::PAD, _ => at.0 - crate::canvas::PAD };
            let h = size * 1.35;
            let mut b = Shape { x: left, y: at.1 - size * 1.05, w, h, group, text: Some(Doc { paras: vec![Rc::new(p)], loose: false, ..Doc::default() }), ..Shape::default() };
            if turn.abs() > 0.01 {
                // It turns around its start, not around its middle.
                let mid = M::turn(turn, at).at(b.mid());
                (b.x, b.y, b.turn) = (mid.0 - w * 0.5, mid.1 - h * 0.5, turn);
            }
            self.out.push(Rc::new(b));
        }
    }
}

fn ids<'a>(n: &'a Node, out: &mut HashMap<String, &'a Node>) {
    if let Some(i) = n.attr("id") {
        out.insert(i.to_string(), n);
    }
    for k in &n.kids {
        ids(k, out);
    }
}

pub fn read(xml: &str) -> Option<(Vec<Rc<Shape>>, P)> {
    let top = Node::read(xml.trim_start_matches('\u{feff}'))?;
    let root = top.find("svg")?;
    let view = numbers(root.attr("viewBox").unwrap_or(""));
    let side = |k: &str, i: usize| root.attr(k).filter(|v| !v.ends_with('%')).and_then(|v| Some(numbers(v).first()? * if v.ends_with("mm") { 96.0 / 25.4 } else if v.ends_with("cm") { 96.0 / 2.54 } else if v.ends_with("in") { 96.0 } else if v.ends_with("pt") { 4.0 / 3.0 } else { 1.0 })).or(view.get(i).copied()).filter(|v| *v > 0.0);
    let size = (side("width", 2).unwrap_or(300.0), side("height", 3).unwrap_or(150.0));
    let mut r = Reading { rules: Vec::new(), shades: HashMap::new(), ids: HashMap::new(), out: Vec::new() };
    ids(root, &mut r.ids);
    let mut css = Vec::new();
    root.every("style", &mut css);
    for c in css.iter().map(|c| c.words()) {
        for rule in c.split('}') {
            if let Some((names, body)) = rule.split_once('{') {
                r.rules.extend(names.split(',').map(|n| (n.trim().to_string(), body.to_string())));
            }
        }
    }
    for kind in ["linearGradient", "radialGradient"] {
        let mut all = Vec::new();
        root.every(kind, &mut all);
        for g in all {
            let Some(id) = g.attr("id") else { continue };
            // (Stops may stand in another one.)
            let from = if g.find("stop").is_some() { Some(g) } else { g.attr("href").and_then(|h| r.ids.get(h.trim_start_matches('#')).copied()) };
            let stops: Vec<Color> = from.iter().flat_map(|g| g.all("stop")).map(|s| {
                let css: HashMap<&str, &str> = props(s.attr("style").unwrap_or("")).collect();
                let get = |k: &str| css.get(k).copied().or(s.attr(k));
                let c = color(get("stop-color").unwrap_or("black")).unwrap_or(Color::BLACK);
                c.with_alpha(c.a as f32 / 255.0 * get("stop-opacity").and_then(|v| v.parse().ok()).unwrap_or(1.0))
            }).collect();
            let v = |k: &str, d: f32| g.attr(k).and_then(|v| Some(numbers(v).first()? / if v.ends_with('%') { 100.0 } else { 1.0 })).unwrap_or(d);
            let (p, q) = ((v("x1", 0.0), v("y1", 0.0)), (v("x2", 1.0), v("y2", 0.0)));
            let angle = (q.1 - p.1).atan2(q.0 - p.0).to_degrees();
            if let (Some(a), Some(b)) = (stops.first(), stops.last()) {
                r.shades.insert(id.to_string(), (Fill { a: *a, b: (stops.len() > 1).then_some(*b), angle }, p, q));
            }
        }
    }
    let m = if view.len() == 4 && view[2] > 0.0 && view[3] > 0.0 {
        let k = (size.0 / view[2]).min(size.1 / view[3]);
        M::shift((size.0 - view[2] * k) * 0.5, (size.1 - view[3] * k) * 0.5).after(M::scale(k, k)).after(M::shift(-view[0], -view[1]))
    } else {
        M::NONE
    };
    let look = Look { size: 16.0, ..Look::default() };
    r.node(root, &Style { fill: Some(Color::BLACK.into()), line: None, thick: 1.0, fill_a: 1.0, line_a: 1.0, all: 1.0, even: false, look, middle: 0, m }, 0, 0);
    Some((r.out, size))
}

/// A line drawn by hand, made into few smooth curves.
pub fn smooth(points: &[P], close: bool) -> Vec<Seg> {
    let mut keep = vec![points[0]];
    for p in points {
        if keep.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) > 6.0) {
            keep.push(*p);
        }
    }
    if let Some(p) = points.last().filter(|p| keep.last() != Some(p)) {
        keep.push(*p);
    }
    // Every other one a little to the middle of its neighbours: a hand shakes.
    let soft: Vec<P> = (0..keep.len()).map(|i| if i == 0 || i + 1 == keep.len() { keep[i] } else { ((keep[i - 1].0 + 2.0 * keep[i].0 + keep[i + 1].0) / 4.0, (keep[i - 1].1 + 2.0 * keep[i].1 + keep[i + 1].1) / 4.0) }).collect();
    let mut out = vec![Seg::Move(soft[0].0, soft[0].1)];
    let last = soft.len() - 1;
    for i in 0..last {
        let (a, b, c, d) = (soft[i.saturating_sub(1)], soft[i], soft[i + 1], soft[(i + 2).min(last)]);
        out.push(Seg::Curve(b.0 + (c.0 - a.0) / 6.0, b.1 + (c.1 - a.1) / 6.0, c.0 - (d.0 - b.0) / 6.0, c.1 - (d.1 - b.1) / 6.0, c.0, c.1));
    }
    if close {
        out.push(Seg::Close);
    }
    out
}

/// A shape's words as curves, to bend and cut like any other path.
pub fn outlines(s: &Shape, store: &Store, text: &mut TextEngine, ink: Color) -> Vec<Rc<Shape>> {
    let Some((d, pages, dy)) = s.pages(text) else { return Vec::new() };
    let mut out = Vec::new();
    for (i, l) in pages.lines.iter().enumerate() {
        let (x0, _) = pages.start(&d, i);
        for q in &l.line().pieces {
            let x = s.x + x0 + pages.x_of(&d, text, i, q.range.start);
            let segs = store.words(&d.paras[l.para].text[q.range.clone()], (q.look.face, q.look.bold, q.look.italic), q.look.size, (x, s.y + dy + l.y + l.line().base));
            if !flat(&segs, M::NONE, 1.0).is_empty() {
                out.push(Rc::new(Shape { fill: Some(q.look.ink.unwrap_or(ink).into()), ..Shape::from_path(&moved(&segs, s.matrix())) }));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_drawings_come_back_the_same() {
        let mut t = TextEngine::new(256);
        leafy_shell::fonts::load_defaults(&mut t);
        let c = Color::rgb(10, 200, 30);
        let mut words = crate::canvas::words("Ala ma <kota> & psa, a do tego bardzo długie zdanie\nKoniec", 14.0, true, 1, Some(c));
        words.para(1).style(0..3, |l| l.italic = true);
        let mut line = Shape { form: Form::Line(false, false, false), line: Some(c), thick: 3.0, ..Shape::default() };
        line.set_ends((50.0, 10.0), (20.0, 90.0));
        let all = vec![
            Shape { form: Form::Rect(0.25), x: 10.0, y: 20.0, w: 120.0, h: 80.0, turn: 30.0, fill: Some(Fill { a: c, b: Some(Color::rgb(1, 2, 3)), angle: 45.0 }), text: Some(words), anchor: 1, ..Shape::default() },
            Shape { form: Form::Ellipse, x: 5.0, y: 5.0, w: 50.0, h: 20.0, fill: Some(c.into()), group: 3, ..Shape::default() },
            line,
        ];
        let all: Vec<Rc<Shape>> = all.into_iter().map(Rc::new).collect();
        let xml = write(&all, (300.0, 200.0), None, &mut t);
        let (back, size) = read(&xml).unwrap();
        assert_eq!(size, (300.0, 200.0));
        assert_eq!(back.len(), 3);
        for (a, b) in all.iter().zip(&back) {
            let near = |a: f32, b: f32| (a - b).abs() < 0.02;
            assert!(near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h) && near(a.turn, b.turn), "{a:?} {b:?}");
            assert_eq!((a.line, a.group, a.anchor), (b.line, b.group, b.anchor));
            assert_eq!(a.fill.map(|f| (f.a, f.b, f.angle.round())), b.fill.map(|f| (f.a, f.b, f.angle.round())));
            assert_eq!(a.text.as_ref().map(|t| &t.paras), b.text.as_ref().map(|t| &t.paras));
        }
        assert!(matches!(back[0].form, Form::Rect(r) if (r - 0.25).abs() < 0.01));
        assert_eq!(unbase64(&base64(b"abcd\xff")), b"abcd\xff");
    }

    #[test]
    fn others_drawings_are_read() {
        let xml = r##"<?xml version="1.0"?><svg viewBox="0 0 24 24" width="48" height="48"><style>.a{fill:#f00}</style>
          <g transform="translate(2 2)"><path class="a" d="M0 0h10v10h-10z m2,2 3 0"/><circle cx="5" cy="5" r="2" style="fill:none;stroke:blue;stroke-width:2"/></g>
          <path d="M12 2a10 10 0 1020 0"/><text x="4" y="20" font-size="6">Hej <tspan font-weight="bold">tam</tspan></text></svg>"##;
        let (s, size) = read(xml).unwrap();
        assert_eq!((size, s.len()), ((48.0, 48.0), 4));
        assert_eq!((s[0].x, s[0].y, s[0].w, s[0].fill.unwrap().a), (4.0, 4.0, 20.0, Color::rgb(255, 0, 0)));
        assert_eq!((s[1].x, s[1].w, s[1].thick, s[1].line), (10.0, 8.0, 4.0, Some(Color::rgb(0, 0, 255))));
        assert!(s[2].w > 39.0 && s[2].w < 41.0 && (s[2].h - 20.0).abs() < 1.0, "{:?}", s[2]);
        let d = s[3].text.as_ref().unwrap();
        assert_eq!((d.paras[0].text.as_str(), d.paras[0].look(6).bold, d.paras[0].look(1).size), ("Hej tam", true, 12.0));
        assert_eq!(numbers("1-2.5.3e1,4"), [1.0, -2.5, 3.0, 4.0]);
        assert_eq!(arc_numbers("10 10 0 1020 0"), [10.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0]);
    }
}
