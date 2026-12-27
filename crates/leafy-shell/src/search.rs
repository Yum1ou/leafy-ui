//! Glitter-style search (Search.qml): a handle at an edge of the screen grows
//! into a field with a result list. No full-screen dim. Results are apps, calculator, open windows, settings, system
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
pub const MAX_ROWS: usize = 14;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchHit {
    /// Start a countdown of so many seconds; 0 stops it.
    Timer(u32),
    App(usize),
    /// Forget what was copied.
    ClipsClear,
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
    /// One option: its label, and the page it is on.
    Setting(String, settings::Section),
    Power(crate::power::PowerAction),
    Command(String),
    Web(String),
    /// A copied text.
    Clip(String),
}

#[derive(Clone, Debug)]
pub struct SearchPanel {
    pub open: bool,
    /// It lists the clipboard's history instead of everything.
    pub clips: bool,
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
            clips: false,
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

/// Where the handle waits: `(config value, label)`.
pub const EDGES: &[(&str, &str)] = &[
    ("left", "Icon at the left edge"),
    ("right", "Icon at the right edge"),
    ("top", "Field at the top edge"),
    ("bottom", "Field at the bottom edge"),
    ("off", "Off"),
];
/// Where the open field stands.
pub const PLACES: &[(&str, &str)] = &[("auto", "Automatic"), ("top", "Top"), ("middle", "Middle"), ("bottom", "Bottom")];

/// Where the search comes from and where it opens.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    edge: usize,
    at: usize,
    /// The screen less its bars.
    work: Rect,
}

impl Place {
    pub fn new(edge: &str, at: &str, work: Rect) -> Self {
        let find = |list: &[(&str, &str)], v: &str| list.iter().position(|e| e.0 == v).unwrap_or(0);
        Self { edge: find(EDGES, edge), at: find(PLACES, at), work }
    }

    pub fn off(&self) -> bool {
        self.edge == 4
    }

    fn field(&self) -> bool {
        self.edge >= 2
    }

    /// The results stand above the field.
    fn upward(&self) -> bool {
        self.at == 3 || (self.at == 0 && self.edge == 3)
    }

    /// The handle pulled out: an icon at a side, a field at the top or bottom.
    pub fn handle(&self, scale: f32) -> Rect {
        let (work, gap) = (self.work, 8.0 * scale);
        if self.field() {
            let (w, h) = ((380.0 * scale).min(work.w * 0.7), 46.0 * scale);
            let y = if self.edge == 3 { work.bottom() - h - gap } else { work.y + gap };
            return Rect::new(work.x + (work.w - w) * 0.5, y, w, h);
        }
        let side = 54.0 * scale;
        let x = if self.edge == 1 { work.right() - side - gap } else { work.x + gap };
        Rect::new(x, work.y + (work.h - side) * 0.5, side, side)
    }

    /// The pointer here calls the handle out; once `out`, near it is enough.
    pub fn calls(&self, screen: Rect, scale: f32, out: bool, x: f32, y: f32) -> bool {
        let h = self.handle(scale);
        let (thin, near, along) = (3.0 * scale, 26.0 * scale, 28.0 * scale);
        let zone = match self.edge {
            0 => Rect::new(screen.x, h.y - along, if out { h.right() + near - screen.x } else { thin }, h.h + 2.0 * along),
            1 => {
                let x = if out { h.x - near } else { screen.right() - thin };
                Rect::new(x, h.y - along, screen.right() - x + 1.0, h.h + 2.0 * along)
            }
            2 => Rect::new(h.x - along, screen.y, h.w + 2.0 * along, if out { h.bottom() + near - screen.y } else { thin }),
            3 => {
                let y = if out { h.y - near } else { screen.bottom() - thin };
                Rect::new(h.x - along, y, h.w + 2.0 * along, screen.bottom() - y + 1.0)
            }
            _ => return false,
        };
        zone.contains(x, y)
    }
}

/// Geometry at `progress` (0 = the handle, 1 = open).
pub fn layout_for(screen: Rect, scale: f32, progress: f32, place: Place) -> Layout {
    let p = progress.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| a + (b - a) * p;
    let from = place.handle(scale);
    let row_w = (PILL_W * scale).min(screen.w * 0.92);
    let end_h = (PILL_H * scale).min(screen.h * 0.2);
    let gap = 12.0 * scale;
    let work = place.work;
    let end_y = if place.upward() {
        // Glitter keeps 78 below it; a tall dock pushes it higher.
        (screen.bottom() - end_h - 78.0 * scale).min(work.bottom() - end_h - gap)
    } else {
        match place.at {
            1 => work.y + gap,
            2 => screen.y + screen.h * 0.36,
            _ => screen.y + screen.h * 0.20,
        }
        .max(work.y + gap)
    };
    let end_x = screen.x + (screen.w - row_w) * 0.5;
    let pill = Rect::new(mix(from.x, end_x), mix(from.y, end_y), mix(from.w, row_w), mix(from.h, end_h));
    let row_h = ROW_H * row_w / PILL_W;
    // What fits beside the open field.
    let room = if place.upward() { end_y - gap - work.y - gap } else { work.bottom() - end_y - end_h - 2.0 * gap };
    let fit = (((room + ROW_GAP) / (row_h + ROW_GAP)) as usize).clamp(1, MAX_ROWS);
    Layout {
        pill,
        results: Rect::new(end_x, pill.bottom() + gap, row_w, row_h * fit as f32),
        rows: fit,
        row_w,
        first_y: pill.bottom() + gap,
    }
}

/// Compute rows for the current hit count, so click tests and painting agree.
pub fn layout_with(screen: Rect, scale: f32, progress: f32, hits: usize, place: Place) -> Layout {
    let mut l = layout_for(screen, scale, progress, place);
    l.rows = hits.min(l.rows);
    let row_h = ROW_H * l.row_w / PILL_W;
    l.results.h = (l.rows as f32 * (row_h + ROW_GAP) - ROW_GAP).max(0.0);
    if place.upward() {
        l.first_y = l.pill.y - 12.0 * scale - l.results.h;
        l.results.y = l.first_y;
    }
    l
}

/// The handle at the edge of the screen, `out` of it 0..1.
pub fn paint_handle(place: Place, out: f32, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32, screen: Rect, weight: leafy_core::config::IconWeight) {
    if out <= 0.01 || place.off() {
        return;
    }
    let start = scene.cmds.len();
    let mut r = place.handle(scale);
    let hidden = 1.0 - out;
    match place.edge {
        0 => r.x -= (r.right() - screen.x + 8.0 * scale) * hidden,
        1 => r.x += (screen.right() - r.x + 8.0 * scale) * hidden,
        // Behind a bar it would slide over it: a short way and a fade.
        2 => r.y -= 24.0 * scale * hidden,
        _ => r.y += 24.0 * scale * hidden,
    }
    let radius = if theme.sharp { 0.0 } else if place.field() { r.h * 0.5 } else { 18.0 * scale };
    scene.push_shadow_off(r, 6.0 * scale, radius, Color::BLACK.with_alpha(0.28), 14.0 * scale);
    scene.push_glass(r, radius, crate::panel_glass(theme, theme.roles.container, 0.96));
    let side = 22.0 * scale;
    let x = if place.field() { r.x + 18.0 * scale } else { r.x + (r.w - side) * 0.5 };
    iconfont::draw(scene, text, Rect::new(x, r.y + (r.h - side) * 0.5, side, side), glyph::MAGNIFYING_GLASS, weight, theme.roles.on_surface);
    if place.field() {
        quads.clear();
        let px = 15.0 * scale;
        let hint = fit_line(text, leafy_core::i18n::t("Search apps, files and settings"), 0, px, r.w - 70.0 * scale);
        text.layout(&hint, 0, px, r.x + 52.0 * scale, r.y + r.h * 0.5 + px * 0.35, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(r));
    }
    if place.field() && out < 0.999 {
        scene.fade_from(start, out.clamp(0.0, 1.0));
    }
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
    place: Place,
) {
    let progress = panel.spring.position.clamp(0.0, 1.0);
    if !panel.open && progress <= 0.005 {
        return;
    }
    let l = layout_with(screen, scale, progress, panel.hits.len(), place);
    let pill = l.pill;
    let fade = (progress * 3.0).min(1.0);
    // Rows follow the closing spring instead of vanishing in one frame.
    let close_fade = if panel.open { 1.0 } else { progress };
    let radius = (20.0 * scale).max(8.0);
    scene.push_shadow_off(pill, 7.0 * scale,
        radius,
        Color::BLACK.with_alpha(0.30 * fade),
        16.0 * scale,
    );
    let mut glass = crate::panel_glass(theme, theme.roles.container, 0.96);
    glass.fade *= fade;
    scene.push_glass(pill, radius, glass);
    // It lies over windows full of text: the glass alone is hard to read on.
    let veil = theme.roles.container.with_alpha(0.62);
    scene.push_solid(pill, radius, veil.with_alpha(0.62 * fade * close_fade));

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
    // The words come once the field is wide enough for them.
    let words = ((progress - 0.45) * 1.8).clamp(0.0, 1.0);
    let query_px = 16.0 * scale;
    let baseline = pill.y + pill.h * 0.5 + query_px * 0.35;
    if panel.query.is_empty() {
        let hint = leafy_core::i18n::t(match panel.clips {
            true if panel.hits.is_empty() => "Clipboard is empty",
            true => "Search the clipboard…",
            false => "Search apps, files, settings, calculations…",
        });
        quads.clear();
        text.layout(
            hint,
            0,
            query_px,
            pill.x + 56.0 * scale,
            baseline,
            theme.roles.on_surface_variant.with_alpha(words),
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
            theme.roles.on_surface.with_alpha(words),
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
    for (index, hit) in panel.hits.iter().take(l.rows).enumerate() {
        let row = Rect::new(l.results.x, l.first_y + index as f32 * (row_h + ROW_GAP), l.row_w, row_h);
        let (fade_in, scale_in) = if animations {
            // Glitter lets the field arrive first; the nearest row leads.
            let nth = if place.upward() { l.rows - 1 - index } else { index };
            let delay = 0.09 + nth.min(8) as f32 * 0.036;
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
        let selected = panel.selected == index && (panel.clips || !panel.query.trim().is_empty());
        // The same glass as the pill above; one grouped list, as everywhere.
        let last = index + 1 == l.rows;
        let (big, small) = ((24.0 * scale).min(draw.h * 0.5), 6.0 * scale);
        let corners = leafy_render::Corners {
            tl: if index == 0 { big } else { small },
            tr: if index == 0 { big } else { small },
            br: if last { big } else { small },
            bl: if last { big } else { small },
        };
        scene.push_glass_corners(draw, corners, crate::panel_glass(theme, theme.roles.container, 0.96 * fade_in));
        scene.push_solid_corners(draw, corners, veil.with_alpha(0.62 * fade_in));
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
                    // The same icon (and letter disc) as the dock and drawer.
                    crate::shell::paint_app_icon(icon, app, icon_cache, theme, text, scene);
                }
            }
            SearchHit::Calc { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::PLUS);
            }
            SearchHit::Timer(s) => {
                title = if *s == 0 { leafy_core::i18n::t("Stop the timer").into() } else { format!("{} {}", leafy_core::i18n::t("Timer"), leafy_core::clock::digits(*s)) };
                sub = leafy_core::i18n::t(if *s == 0 { "Enter stops it" } else { "Enter starts it" }).into();
                glyph_ch = Some(if *s == 0 { glyph::X } else { glyph::PLAY });
            }
            SearchHit::Color { title: t, sub: s, .. } => {
                title = t.clone();
                sub = s.clone();
                glyph_ch = Some(glyph::EYEDROPPER);
            }
            SearchHit::File { path, is_dir } => {
                title = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                sub = if *is_dir {
                    format!("{} · {path}", leafy_core::i18n::t("Folder"))
                } else {
                    format!("{} · {path}", leafy_core::i18n::t("File"))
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
            SearchHit::Setting(label, section) => {
                title = label.clone();
                sub = format!("{} · {}", leafy_core::i18n::t("Settings"), section.name());
                glyph_ch = Some(glyph::GEAR);
            }
            SearchHit::Power(action) => {
                title = leafy_core::i18n::t(action.label()).to_string();
                sub = leafy_core::i18n::t("System action").to_string();
                glyph_ch = Some(action.glyph());
            }
            SearchHit::Command(cmd) => {
                title = cmd.clone();
                sub = leafy_core::i18n::t("Run command in a shell").to_string();
                glyph_ch = Some(glyph::TERMINAL);
            }
            SearchHit::ClipsClear => {
                title = leafy_core::i18n::t("Clear the history").to_string();
                sub = leafy_core::i18n::t("It is only kept in memory").to_string();
                glyph_ch = Some(leafy_apps::icon::TRASH);
            }
            SearchHit::Clip(text) => {
                // Its first words on one line, and how much more there is.
                title = text.split_whitespace().take(40).collect::<Vec<_>>().join(" ").chars().take(200).collect();
                let (lines, chars) = (text.trim_end().lines().count(), text.chars().count());
                sub = if lines > 1 { format!("{lines} {}", leafy_core::i18n::t("lines")) } else { format!("{chars} {}", leafy_core::i18n::t("characters")) };
                glyph_ch = Some(glyph::CLIPBOARD);
            }
            SearchHit::Web(q) => {
                title = format!("{}: {q}", leafy_core::i18n::t("Search the web"));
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
            let sub = fit_line(text, leafy_core::i18n::t(&sub), 0, 12.0 * scale, draw.w - 76.0 * scale);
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
/// "timer 5", "minutnik 1:30", "timer 2 h", "45 s timer": seconds; without a
/// time `Some(0)`.
pub fn timer(raw: &str) -> Option<u32> {
    let q = raw.to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let at = words.iter().position(|w| matches!(*w, "timer" | "minutnik" | "odlicz" | "countdown"))?;
    let rest: String = words.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, w)| *w).collect();
    let cut = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, ':' | '.' | ','))).unwrap_or(rest.len());
    let (n, unit) = rest.split_at(cut);
    if n.is_empty() {
        return rest.is_empty().then_some(0);
    }
    let secs = if n.contains(':') {
        n.split(':').try_fold(0.0, |a, p| Some(a * 60.0 + p.parse::<f64>().ok()?))?
    } else {
        let k = match unit {
            "" | "m" | "min" | "minut" | "minuty" | "minutę" | "minute" | "minutes" => 60.0,
            "s" | "sek" | "sec" | "sekund" | "sekundy" | "second" | "seconds" => 1.0,
            "h" | "g" | "godz" | "godzin" | "godziny" | "godzinę" | "godzina" | "hour" | "hours" => 3600.0,
            _ => return None,
        };
        n.replace(',', ".").parse::<f64>().ok()? * k
    };
    (1.0..=86400.0).contains(&secs).then_some(secs as u32)
}

#[cfg(test)]
#[test]
fn a_timer_is_understood() {
    for (q, s) in [("timer 5", Some(300)), ("minutnik 1:30", Some(90)), ("45 s timer", Some(45)), ("timer 1,5 h", Some(5400)), ("timer", Some(0)), ("timer app", None), ("5 min", None), ("timer 0", None)] {
        assert_eq!(timer(q), s, "{q}");
    }
}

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
        let place = |e: &str, at: &str| Place::new(e, at, Rect::new(0.0, 40.0, 1600.0, 800.0));
        let l = layout_for(s, 1.0, 1.0, place("left", "auto"));
        assert!((l.pill.w - 540.0).abs() < 0.01);
        assert!((l.pill.h - 58.0).abs() < 0.01);
        assert!((l.pill.y - 180.0).abs() < 0.01);
        let l = layout_with(s, 1.0, 1.0, 3, place("left", "auto"));
        assert_eq!(l.rows, 3);
        assert!(l.row(1).y > l.row(0).y);
        assert!(l.row_at(l.results.x + 4.0, l.first_y + 4.0) == Some(0));
        // Wherever it comes from and opens, it all stays between the bars.
        for (e, _) in EDGES {
            for (at, _) in PLACES {
                let p = place(e, at);
                let l = layout_with(s, 1.0, 1.0, 99, p);
                assert!(l.rows >= 4, "{e} {at}: {}", l.rows);
                assert!(l.row(0).y >= 40.0 && l.row(l.rows - 1).bottom() <= 840.0 && l.pill.bottom() <= 840.0, "{e} {at}");
                assert_eq!(l.row(0).y < l.pill.y, *at == "bottom" || (*e == "bottom" && *at == "auto"));
                let h = p.handle(1.0);
                assert!(h.y >= 40.0 && h.bottom() <= 840.0);
                assert_eq!(p.calls(s, 1.0, true, h.x + 5.0, h.y + 5.0), *e != "off");
                assert!(!p.calls(s, 1.0, false, 800.0, 450.0));
            }
        }
        let left = place("left", "auto");
        assert!(left.calls(s, 1.0, false, 0.0, 440.0) && !left.calls(s, 1.0, false, 40.0, 440.0) && !left.calls(s, 1.0, false, 0.0, 100.0));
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
