//! Glitter-style search (Search.qml): a pill that expands near the top of the
//! screen with a result list underneath. No full-screen dim, no separate edge
//! button. Results are apps, calculator, open windows, settings, system
//! actions and a web fallback; arrows/Tab move the selection and Enter runs it.

use crate::apps::AppIndex;
use crate::iconcache::IconCache;
use crate::iconfont::{self, glyph};
use crate::settings;
use leafy_core::layout::Rect;
use leafy_core::spring::SpringState;
use leafy_core::state::WindowId;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::time::Instant;

pub const PILL_W: f32 = 540.0;
pub const PILL_H: f32 = 58.0;
pub const ROW_H: f32 = 58.0;
pub const ROW_GAP: f32 = 2.0;
/// Rows the panel is laid out for; more hits are cut off.
pub const MAX_ROWS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchHit {
    App(usize),
    Calc {
        title: String,
        sub: String,
        copy: String,
    },
    Color {
        title: String,
        sub: String,
        copy: String,
    },
    File {
        path: String,
        is_dir: bool,
    },
    Window {
        id: WindowId,
        title: String,
        sub: String,
    },
    Settings(settings::Section),
    System {
        title: String,
        sub: String,
        cmd: String,
    },
    Command(String),
    Web(String),
}

#[derive(Clone, Debug)]
pub struct SearchPanel {
    pub open: bool,
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub selected: usize,
    /// 0 = closed, 1 = fully open. Retargetable, so closing mid-open reverses
    /// smoothly instead of snapping.
    pub spring: SpringState,
    pub opened_at: Option<Instant>,
}

impl Default for SearchPanel {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            hits: Vec::new(),
            selected: 0,
            spring: SpringState::at(0.0),
            opened_at: None,
        }
    }
}

pub struct Layout {
    pub pill: Rect,
    /// Whole result column (for outside-click checks).
    pub results: Rect,
    pub rows: usize,
    pub row_w: f32,
    pub first_y: f32,
}

impl Layout {
    pub fn row(&self, index: usize) -> Rect {
        Rect::new(
            self.results.x,
            self.first_y + index as f32 * (ROW_H * self.row_w / PILL_W + ROW_GAP),
            self.row_w,
            ROW_H * self.row_w / PILL_W,
        )
    }

    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.rows).find(|i| self.row(*i).contains(x, y))
    }
}

/// Geometry at `progress` (0 = collapsed near the top edge, 1 = open).
pub fn layout_for(screen: Rect, scale: f32, progress: f32) -> Layout {
    let p = progress.clamp(0.0, 1.0);
    let target_w = (PILL_W * scale).min(screen.w * 0.92);
    let start_w = (380.0 * scale).min(target_w);
    let w = start_w + (target_w - start_w) * p;
    let start_h = (46.0 * scale).min(target_w);
    let h = start_h + ((PILL_H * scale).min(screen.h * 0.2) - start_h) * p;
    let cx = screen.x + screen.w * 0.5;
    let start_y = screen.y + 7.0 * scale;
    let end_y = screen.y + screen.h * 0.20;
    let y = start_y + (end_y - start_y) * p;
    let pill = Rect::new(cx - w * 0.5, y, w, h);
    // Rows share the pill's current width, so they grow with it instead of
    // appearing at full width while the pill is still expanding.
    let row_w = w;
    let first_y = pill.bottom() + 12.0 * scale;
    let row_h = ROW_H * row_w / PILL_W;
    Layout {
        pill,
        results: Rect::new(pill.x, first_y, row_w, row_h * MAX_ROWS as f32),
        rows: 0,
        row_w,
        first_y,
    }
}

/// Compute rows for the current hit count, so click tests and painting agree.
pub fn layout_with(screen: Rect, scale: f32, progress: f32, hits: usize) -> Layout {
    let mut l = layout_for(screen, scale, progress);
    l.rows = hits.min(MAX_ROWS);
    let row_h = ROW_H * l.row_w / PILL_W;
    l.results.h = (l.rows as f32 * (row_h + ROW_GAP) - ROW_GAP).max(0.0);
    l
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &SearchPanel,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    apps: &AppIndex,
    icon_cache: &mut IconCache,
    weight: leafy_core::config::IconWeight,
    animations: bool,
) {
    let progress = panel.spring.position.clamp(0.0, 1.0);
    if !panel.open && progress <= 0.005 {
        return;
    }
    let l = layout_with(screen, scale, progress, panel.hits.len());
    let pill = l.pill;
    let fade = (progress * 3.0).min(1.0);
    // Rows follow the closing spring instead of vanishing in one frame.
    let close_fade = if panel.open { 1.0 } else { progress };
    let radius = (20.0 * scale).max(8.0);
    scene.push_shadow(
        Rect::new(pill.x, pill.y + 7.0 * scale, pill.w, pill.h),
        radius,
        Color::BLACK.with_alpha(0.30 * fade),
        16.0 * scale,
    );
    let mut glass = crate::panel_glass(theme, theme.roles.surface, 0.88);
    glass.opacity *= fade;
    scene.push_glass(pill, radius, glass);

    // Magnifier + query.
    iconfont::draw(
        scene,
        text,
        Rect::new(
            pill.x + 22.0 * scale,
            pill.y + (pill.h - 20.0 * scale) * 0.5,
            20.0 * scale,
            20.0 * scale,
        ),
        glyph::MAGNIFYING_GLASS,
        weight,
        theme.roles.on_surface_variant,
    );
    let query_px = 16.0 * scale;
    let baseline = pill.y + pill.h * 0.5 + query_px * 0.35;
    if panel.query.is_empty() {
        let hint = "Search apps, windows, settings, calculations…";
        quads.clear();
        text.layout(
            hint,
            0,
            query_px,
            pill.x + 56.0 * scale,
            baseline,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(pill));
    } else {
        quads.clear();
        text.layout(
            &panel.query,
            0,
            query_px,
            pill.x + 56.0 * scale,
            baseline,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(pill));
        // Text cursor: the renderer has no TextInput, so a 2 px accent bar at
        // the end of the query is the whole caret.
        if panel.open {
            let caret_x = pill.x + 58.0 * scale + text.measure(&panel.query, 0, query_px);
            scene.push_solid(
                Rect::new(caret_x, pill.y + pill.h * 0.5 - 9.0 * scale, 2.0 * scale, 18.0 * scale),
                1.0 * scale,
                theme.roles.primary,
            );
        }
    }

    // Results: each row rises in with the Glitter cascade (36 ms per row,
    // 240 ms fade, 360 ms OutBack scale). The stagger is time-based, so it
    // looks identical at 60 and 144 Hz.
    let now = Instant::now();
    let elapsed = panel
        .opened_at
        .map(|t| now.saturating_duration_since(t).as_secs_f32())
        .unwrap_or(1.0);
    let row_h = ROW_H * l.row_w / PILL_W;
    for (index, hit) in panel.hits.iter().take(MAX_ROWS).enumerate() {
        let row = Rect::new(l.results.x, l.first_y + index as f32 * (row_h + ROW_GAP), l.row_w, row_h);
        let (fade_in, scale_in) = if animations {
            let delay = (index.min(8) as f32 * 36.0) / 1000.0;
            let t = elapsed - delay;
            if t <= 0.0 {
                continue;
            }
            let f = theme.ease_decel.eval((t / 0.240).clamp(0.0, 1.0));
            let u = (t / 0.360).clamp(0.0, 1.0);
            let over = 1.70158f32;
            let back = 1.0 + (over + 1.0) * (u - 1.0).powi(3) + over * (u - 1.0).powi(2);
            (f, 0.94 + 0.06 * back)
        } else {
            (1.0, 1.0)
        };
        let fade_in = fade_in * close_fade;
        if fade_in <= 0.01 {
            continue;
        }
        let cx = row.x + row.w * 0.5;
        let cy = row.y + row.h * 0.5;
        let draw = Rect::new(
            cx - row.w * scale_in * 0.5,
            cy - row.h * scale_in * 0.5,
            row.w * scale_in,
            row.h * scale_in,
        );
        let selected = panel.selected == index && !panel.query.trim().is_empty();
        // Solid rows: eight blurred panes per frame made typing feel heavy on
        // low-end GPUs. The panel itself keeps the glass, the rows do not.
        scene.push_solid(
            draw,
            (16.0 * scale).max(6.0),
            theme.roles.container_high.with_alpha(0.90 * fade_in),
        );
        if selected {
            scene.push_solid(
                Rect::new(draw.x + 2.0 * scale, draw.y + 2.0 * scale, draw.w - 4.0 * scale, draw.h - 4.0 * scale),
                (14.0 * scale).max(6.0),
                theme.roles.primary.with_alpha(0.20 * fade_in),
            );
        }

        let icon_size = 38.0 * scale;
        let icon = Rect::new(draw.x + 10.0 * scale, draw.y + (draw.h - icon_size) * 0.5, icon_size, icon_size);
        let mut title = String::new();
        let mut sub = String::new();
        let mut glyph_ch = None;
        match hit {
            SearchHit::App(index) => {
                if let Some(app) = apps.entries.get(*index) {
                    title = app.name.clone();
                    if let Some(img) = icon_cache.get(&app.icon) {
                        scene.push_image(icon, 12.0 * scale, img);
                    } else {
                        let bg = theme.roles.container_high.mix(theme.roles.primary, 0.22);
                        let fg = theme.roles.primary.mix(theme.roles.on_surface, 0.12);
                        let letter = app.name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?');
                        crate::icons::app_tile(scene, icon, bg, letter, text, fg);
                    }
                }
            }
            SearchHit::Calc { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::SPARKLE);
            }
            SearchHit::Color { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::SPARKLE);
            }
            SearchHit::File { path, is_dir } => {
                title = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                sub = if *is_dir {
                    format!("Folder · {path}")
                } else {
                    format!("File · {path}")
                };
                glyph_ch = Some(if *is_dir { glyph::FOLDER } else { glyph::SQUARES });
            }
            SearchHit::Window { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::SQUARES);
            }
            SearchHit::Settings(section) => {
                title = section.name().to_string();
                sub = section.hint().to_string();
                glyph_ch = Some(glyph::GEAR);
            }
            SearchHit::System { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::POWER);
            }
            SearchHit::Command(cmd) => {
                title = cmd.clone();
                sub = "Run command in a shell".to_string();
                glyph_ch = Some(glyph::TERMINAL);
            }
            SearchHit::Web(q) => {
                title = format!("Search the web: {q}");
                sub = "DuckDuckGo".to_string();
                glyph_ch = Some(glyph::GLOBE);
            }
        }
        if let Some(ch) = glyph_ch {
            scene.push_solid(icon, 13.0 * scale, theme.roles.primary.with_alpha(0.22 * fade_in));
            iconfont::draw(
                scene,
                text,
                Rect::new(icon.x + 7.0 * scale, icon.y + 7.0 * scale, 24.0 * scale, 24.0 * scale),
                ch,
                weight,
                theme.roles.primary.with_alpha(fade_in),
            );
        }

        let title_px = if matches!(hit, SearchHit::Calc { .. } | SearchHit::Color { .. }) {
            19.0 * scale
        } else {
            15.0 * scale
        };
        let title_y = if sub.is_empty() {
            draw.y + draw.h * 0.5 + title_px * 0.35
        } else {
            draw.y + draw.h * 0.5 - 6.0 * scale
        };
        quads.clear();
        let mut title_color = theme.roles.on_surface;
        title_color.a = (title_color.a as f32 * fade_in) as u8;
        let title = fit_line(text, &title, 0, title_px, draw.w - 76.0 * scale);
        text.layout(&title, 0, title_px, draw.x + 60.0 * scale, title_y, title_color, quads);
        if !sub.is_empty() {
            let mut sub_color = theme.roles.on_surface_variant;
            sub_color.a = (sub_color.a as f32 * fade_in) as u8;
            let sub = fit_line(text, &sub, 0, 12.0 * scale, draw.w - 76.0 * scale);
            text.layout(
                &sub,
                0,
                12.0 * scale,
                draw.x + 60.0 * scale,
                draw.y + draw.h * 0.5 + 15.0 * scale,
                sub_color,
                quads,
            );
        }
        scene.push_text(quads, Some(draw));
    }
}

fn fit_line(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
    if text.measure(value, font, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    let mut best = "…".to_string();
    for word in value.split_whitespace() {
        let candidate = if out.is_empty() {
            word.to_string()
        } else {
            format!("{out} {word}")
        };
        if text.measure(&format!("{candidate}…"), font, px) > max_width {
            break;
        }
        out = candidate;
        best = format!("{out}…");
    }
    best
}

/// Small safe calculator: + - * / % ^, parentheses and unary signs. Returns
/// the formatted result only when the text contains a digit and an operator,
/// so typing "2" does not turn into a calculator row.
pub fn arithmetic(input: &str) -> Option<String> {
    let s = input.trim();
    if s.len() < 3
        || !s.chars().any(|c| c.is_ascii_digit())
        || !s.chars().any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | 'x' | '×' | '÷'))
    {
        return None;
    }
    let src: Vec<char> = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            'x' => '*',
            ',' => '.',
            c if c.is_whitespace() => '_',
            c => c,
        })
        .filter(|c| *c != '_')
        .collect();
    let mut parser = Parser { s: &src, i: 0 };
    let value = parser.expr()?;
    if parser.i != src.len() || !value.is_finite() {
        return None;
    }
    let rounded = (value * 1e10).round() / 1e10;
    Some(if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    })
}

/// Parse `#rgb`, `#rrggbb`, `rgb(r, g, b)` or `hsl(h, s%, l%)`.
/// Returns the sRGB triplet, or None when the text is not a colour.
pub fn parse_color(input: &str) -> Option<(u8, u8, u8)> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#').or_else(|| s.strip_prefix("0x")) {
        let digits: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if digits.len() != hex.chars().filter(|c| !c.is_whitespace()).count() {
            return None;
        }
        return match digits.len() {
            3 => Some((
                u8::from_str_radix(&digits[0..1].repeat(2), 16).ok()?,
                u8::from_str_radix(&digits[1..2].repeat(2), 16).ok()?,
                u8::from_str_radix(&digits[2..3].repeat(2), 16).ok()?,
            )),
            6 => Some((
                u8::from_str_radix(&digits[0..2], 16).ok()?,
                u8::from_str_radix(&digits[2..4], 16).ok()?,
                u8::from_str_radix(&digits[4..6], 16).ok()?,
            )),
            _ => None,
        };
    }
    let (kind, body) = s.split_once('(')?;
    let body = body.strip_suffix(')')?;
    let parts: Vec<&str> = body
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    match kind.trim() {
        "rgb" | "rgba" => {
            let mut rgb = [0u8; 3];
            for (i, part) in parts.iter().take(3).enumerate() {
                let value = part
                    .strip_suffix('%')
                    .map(|p| p.parse::<f32>().ok().map(|v| v * 255.0 / 100.0))
                    .unwrap_or_else(|| part.parse::<f32>().ok())?;
                rgb[i] = value.clamp(0.0, 255.0).round() as u8;
            }
            Some((rgb[0], rgb[1], rgb[2]))
        }
        "hsl" | "hsla" => {
            let h = parts[0].trim_end_matches("deg").parse::<f64>().ok()?;
            let s = parts[1].trim_end_matches('%').parse::<f64>().ok()? / 100.0;
            let l = parts[2].trim_end_matches('%').parse::<f64>().ok()? / 100.0;
            Some(hsl_to_rgb(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)))
        }
        _ => None,
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    let (r, g, b) = if s <= f64::EPSILON {
        (l, l, l)
    } else {
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        (
            hue_to_rgb(p, q, h + 1.0 / 3.0),
            hue_to_rgb(p, q, h),
            hue_to_rgb(p, q, h - 1.0 / 3.0),
        )
    };
    (
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn hue_to_rgb(p: f64, q: f64, t: f64) -> f64 {
    let t = if t < 0.0 {
        t + 1.0
    } else if t > 1.0 {
        t - 1.0
    } else {
        t
    };
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 1.0 / 2.0 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l * 100.0);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - r).abs() < f64::EPSILON {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) * 60.0
    } else if (max - g).abs() < f64::EPSILON {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    (h, s * 100.0, l * 100.0)
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d.abs() < f64::EPSILON {
        0.0
    } else if (max - r).abs() < f64::EPSILON {
        60.0 * (((g - b) / d) % 6.0)
    } else if (max - g).abs() < f64::EPSILON {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    (h, if max == 0.0 { 0.0 } else { d / max * 100.0 }, max * 100.0)
}

fn n(v: f64) -> String {
    let rounded = (v * 10.0).round() / 10.0;
    if rounded.fract().abs() < f64::EPSILON {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

/// Colour representations in the same spirit as Glitter's Search.qml:
/// every row copies one notation. Returns None for ordinary search text.
pub fn color_rows(input: &str) -> Option<Vec<SearchHit>> {
    let (r, g, b) = parse_color(input)?;
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let rgb = format!("rgb({r}, {g}, {b})");
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let hsl = format!("hsl({}, {}%, {}%)", n(h), n(s), n(l));
    let (hv, sv, vv) = rgb_to_hsv(r, g, b);
    let hsv = format!("hsv({}, {}%, {}%)", n(hv), n(sv), n(vv));
    let k = 1.0 - (r.max(g).max(b) as f64 / 255.0);
    let cmyk = if k >= 0.999 {
        "cmyk(0%, 0%, 0%, 100%)".to_string()
    } else {
        let c = (1.0 - r as f64 / 255.0 - k) / (1.0 - k);
        let m = (1.0 - g as f64 / 255.0 - k) / (1.0 - k);
        let y = (1.0 - b as f64 / 255.0 - k) / (1.0 - k);
        format!(
            "cmyk({}%, {}%, {}%, {}%)",
            n(c * 100.0),
            n(m * 100.0),
            n(y * 100.0),
            n(k * 100.0)
        )
    };
    Some(vec![
        SearchHit::Color {
            title: hex.clone(),
            sub: "HEX · Enter copies".into(),
            copy: hex,
        },
        SearchHit::Color {
            title: rgb.clone(),
            sub: "RGB · Enter copies".into(),
            copy: rgb,
        },
        SearchHit::Color {
            title: hsl.clone(),
            sub: "HSL · Enter copies".into(),
            copy: hsl,
        },
        SearchHit::Color {
            title: hsv.clone(),
            sub: "HSV · Enter copies".into(),
            copy: hsv,
        },
        SearchHit::Color {
            title: cmyk.clone(),
            sub: "CMYK · Enter copies".into(),
            copy: cmyk,
        },
    ])
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }
    fn term(&mut self) -> Option<f64> {
        let mut v = self.factor()?;
        loop {
            if self.eat('*') {
                v *= self.factor()?;
            } else if self.eat('/') {
                v /= self.factor()?;
            } else if self.eat('%') {
                v %= self.factor()?;
            } else {
                return Some(v);
            }
        }
    }
    fn factor(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat('^') {
            Some(base.powf(self.factor()?))
        } else {
            Some(base)
        }
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            Some(-self.unary()?)
        } else if self.eat('+') {
            self.unary()
        } else {
            self.atom()
        }
    }
    fn atom(&mut self) -> Option<f64> {
        if self.eat('(') {
            let v = self.expr()?;
            return if self.eat(')') { Some(v) } else { None };
        }
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || c == '.')
        {
            self.i += 1;
        }
        if start == self.i {
            return None;
        }
        self.s[start..self.i]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_matches_glitter() {
        let s = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(s, 1.0, 1.0);
        assert!((l.pill.w - 540.0).abs() < 0.01);
        assert!((l.pill.h - 58.0).abs() < 0.01);
        assert!((l.pill.y - 180.0).abs() < 0.01);
        let l = layout_with(s, 1.0, 1.0, 3);
        assert_eq!(l.rows, 3);
        assert!(l.row(1).y > l.row(0).y);
        assert!(l.row_at(l.results.x + 4.0, l.first_y + 4.0) == Some(0));
    }

    #[test]
    fn calculator_is_safe_and_precise() {
        assert_eq!(arithmetic("2 + 2").as_deref(), Some("4"));
        assert_eq!(arithmetic("(3+4)*2").as_deref(), Some("14"));
        assert_eq!(arithmetic("2^10").as_deref(), Some("1024"));
        assert_eq!(arithmetic("10/4").as_deref(), Some("2.5"));
        assert_eq!(arithmetic("2+2*3").as_deref(), Some("8"));
        assert_eq!(arithmetic("2"), None);
        assert_eq!(arithmetic("abc"), None);
        assert_eq!(arithmetic("2+"), None);
        assert_eq!(arithmetic("1/0"), None);
    }

    #[test]
    fn colours_parse_and_format() {
        assert_eq!(parse_color("#ff0000"), Some((255, 0, 0)));
        assert_eq!(parse_color("#0f0"), Some((0, 255, 0)));
        assert_eq!(parse_color("rgb(0, 0, 255)"), Some((0, 0, 255)));
        assert_eq!(parse_color("hsl(210, 100%, 50%)"), Some((0, 127, 255)));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("hello"), None);
        let rows = color_rows("#336699").unwrap();
        assert_eq!(rows.len(), 5);
        assert!(matches!(&rows[0], SearchHit::Color { title, .. } if title == "#336699"));
    }
}
