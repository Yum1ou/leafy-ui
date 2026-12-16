//! Control Center — port of the Glitter `CcGrid` popup (Popups.qml).
//!
//! 392 px card, radius 32, 4-column grid (gap 8, row 66). Tiles are pills that
//! morph to a rounded square when on; sliders are 58 px pills; the media card
//! is 4×2. Header: settings / edit / power round buttons. Edit mode lets the
//! user drag tiles, resize them, remove them and add the missing ones; the
//! layout is stored in `~/.config/leafyui/control-center`.

use crate::iconfont::{self, glyph};
use leafy_core::config::{Config, IconWeight, ModeSetting};
use leafy_core::layout::Rect;
use leafy_core::media::Media;
use leafy_core::spring::SpringState;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

pub use crate::settings::RowKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Wifi,
    Bt,
    Mute,
    Theme,
    Anim,
    Floating,
    Autohide,
    Layout,
    Lock,
    Shot,
    Bright,
    Vol,
    Media,
}

pub const ALL: [Kind; 13] = [
    Kind::Wifi,
    Kind::Bt,
    Kind::Mute,
    Kind::Theme,
    Kind::Anim,
    Kind::Floating,
    Kind::Autohide,
    Kind::Layout,
    Kind::Lock,
    Kind::Shot,
    Kind::Bright,
    Kind::Vol,
    Kind::Media,
];

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Wifi => "wifi",
            Kind::Bt => "bt",
            Kind::Mute => "mute",
            Kind::Theme => "theme",
            Kind::Anim => "anim",
            Kind::Floating => "floating",
            Kind::Autohide => "autohide",
            Kind::Layout => "layout",
            Kind::Lock => "lock",
            Kind::Shot => "shot",
            Kind::Bright => "bright",
            Kind::Vol => "vol",
            Kind::Media => "media",
        }
    }

    pub fn from_id(s: &str) -> Option<Kind> {
        ALL.iter().copied().find(|k| k.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Wifi => "Wi-Fi",
            Kind::Bt => "Bluetooth",
            Kind::Mute => "Mute",
            Kind::Theme => "Dark mode",
            Kind::Anim => "Animations",
            Kind::Floating => "Floating bar",
            Kind::Autohide => "Autohide bar",
            Kind::Layout => "Windows",
            Kind::Lock => "Lock",
            Kind::Shot => "Screenshot",
            Kind::Bright => "Brightness",
            Kind::Vol => "Volume",
            Kind::Media => "Player",
        }
    }

    /// Allowed (w, h) sizes in grid cells; the first one is the default.
    pub fn sizes(self) -> &'static [(u8, u8)] {
        match self {
            Kind::Wifi | Kind::Bt => &[(2, 1), (1, 1)],
            Kind::Mute => &[(1, 1)],
            Kind::Bright | Kind::Vol => &[(4, 1), (3, 1), (2, 1)],
            Kind::Media => &[(4, 2)],
            _ => &[(1, 1), (2, 1)],
        }
    }

    pub fn is_slider(self) -> bool {
        matches!(self, Kind::Bright | Kind::Vol)
    }

    fn glyph(self, on: bool, volume: f32) -> char {
        match self {
            Kind::Wifi => if on { glyph::WIFI_HIGH } else { glyph::WIFI_SLASH },
            Kind::Bt => glyph::BLUETOOTH,
            Kind::Mute | Kind::Vol => {
                if self == Kind::Mute && on || volume <= 0.001 {
                    glyph::SPEAKER_SLASH
                } else if volume < 0.4 {
                    glyph::SPEAKER_LOW
                } else {
                    glyph::SPEAKER_HIGH
                }
            }
            Kind::Theme => glyph::MOON,
            Kind::Anim => glyph::SPARKLE,
            Kind::Floating => glyph::SQUARES,
            Kind::Autohide => glyph::CARET_DOWN,
            Kind::Layout => glyph::SQUARES,
            Kind::Lock => glyph::LOCK,
            Kind::Shot => glyph::CAMERA,
            Kind::Bright => glyph::SUN,
            Kind::Media => glyph::MUSIC_NOTES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub w: u8,
    pub h: u8,
}

impl Item {
    fn new(kind: Kind) -> Item {
        let (w, h) = kind.sizes()[0];
        Item { kind, w, h }
    }
}

pub fn default_items() -> Vec<Item> {
    let it = |k: Kind, w: u8, h: u8| Item { kind: k, w, h };
    vec![
        it(Kind::Wifi, 2, 1),
        it(Kind::Bt, 2, 1),
        it(Kind::Mute, 1, 1),
        it(Kind::Theme, 1, 1),
        it(Kind::Anim, 1, 1),
        it(Kind::Lock, 1, 1),
        it(Kind::Bright, 4, 1),
        it(Kind::Vol, 4, 1),
        it(Kind::Media, 4, 2),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    None,
    Slider(Kind),
    /// Edit mode: tile being carried. `from` is its index; `x`,`y` is the
    /// pointer, `ox`,`oy` the grab offset inside the tile.
    Tile { from: usize, x: f32, y: f32, ox: f32, oy: f32, moved: bool },
}

pub struct ControlCenter {
    pub open: bool,
    pub editing: bool,
    pub items: Vec<Item>,
    /// 0 = closed, 1 = open; overshoots a little (spatial spring).
    pub spring: SpringState,
    /// Per-kind "on" morph 0..1.
    on_t: [f32; 13],
    pub bt_on: bool,
    pub muted: bool,
    /// Local brightness 0..1 (no portable way to read it back).
    pub bright: f32,
    /// Volume while dragging (the audio source lags behind the slider).
    pub vol_drag: Option<f32>,
    pub drag: Drag,
    pub pressed: Option<Kind>,
    /// Edit-mode float phase (radians), advanced only while editing.
    pub phase: f32,
}

impl Default for ControlCenter {
    fn default() -> Self {
        Self {
            open: false,
            editing: false,
            items: default_items(),
            spring: SpringState::at(0.0),
            on_t: [0.0; 13],
            bt_on: false,
            muted: false,
            bright: 0.6,
            vol_drag: None,
            drag: Drag::None,
            pressed: None,
            phase: 0.0,
        }
    }
}

fn idx(k: Kind) -> usize {
    ALL.iter().position(|x| *x == k).unwrap_or(0)
}

/// Read-only world state the panel shows.
pub struct Ctx<'a> {
    pub config: &'a Config,
    pub online: bool,
    pub volume: f32,
    pub media: &'a Media,
}

impl ControlCenter {
    pub fn path() -> std::path::PathBuf {
        leafy_core::paths::config_dir().join("control-center")
    }

    pub fn load() -> Self {
        let mut cc = Self::default();
        if let Ok(s) = std::fs::read_to_string(Self::path()) {
            if let Some(items) = parse_items(&s) {
                cc.items = items;
            }
        }
        cc
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serialize_items(&self.items));
    }

    pub fn visible(&self) -> bool {
        self.open || self.spring.position > 0.01 || self.spring.is_moving()
    }

    pub fn is_moving(&self) -> bool {
        self.editing || self.spring.is_moving() || self.on_t.iter().any(|v| *v > 0.0 && *v < 1.0)
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing = false;
        self.drag = Drag::None;
        self.pressed = None;
        self.vol_drag = None;
    }

    pub fn present(&self, k: Kind) -> bool {
        self.items.iter().any(|i| i.kind == k)
    }

    /// Advance springs and on/off morphs. Returns true while animating.
    pub fn tick(&mut self, dt: f32, ctx: &Ctx, animate: bool) -> bool {
        use leafy_core::spring::{tokens, Spring};
        self.spring.set_target(if self.open { 1.0 } else { 0.0 });
        if animate {
            self.spring.update(Spring::token(tokens::SPATIAL_FAST), dt);
        } else {
            self.spring.reset_to(if self.open { 1.0 } else { 0.0 });
        }
        let mut moving = self.spring.is_moving();
        if self.editing && self.open {
            self.phase = (self.phase + dt * 2.4) % (std::f32::consts::TAU * 60.0);
            moving = true;
        }
        for k in ALL {
            let target = if is_on(self, ctx, k) { 1.0 } else { 0.0 };
            let v = &mut self.on_t[idx(k)];
            if animate {
                let next = *v + (target - *v) * (1.0 - (-dt * 16.0).exp());
                *v = if (target - next).abs() < 0.004 { target } else { next };
            } else {
                *v = target;
            }
            if *v != target {
                moving = true;
            }
        }
        moving
    }
}

fn serialize_items(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| format!("{}:{}x{}", i.kind.id(), i.w, i.h))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn parse_items(s: &str) -> Option<Vec<Item>> {
    let mut out: Vec<Item> = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (id, size) = line.split_once(':')?;
        let kind = Kind::from_id(id.trim())?;
        let (w, h) = size.split_once('x')?;
        let (w, h): (u8, u8) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
        if !kind.sizes().contains(&(w, h)) || out.iter().any(|i| i.kind == kind) {
            return None;
        }
        out.push(Item { kind, w, h });
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Glitter's "first free rectangle" packer. Returns (col, row) per item and
/// the number of rows used.
pub fn pack(items: &[Item]) -> (Vec<(u8, u8)>, u8) {
    let mut used = [[false; 4]; 32];
    let mut out = Vec::with_capacity(items.len());
    let mut rows = 0u8;
    for it in items {
        let w = it.w.min(4) as usize;
        let h = it.h as usize;
        let mut placed = None;
        'search: for y in 0..(32 - h) {
            for x in 0..=(4 - w) {
                if (0..w).all(|i| (0..h).all(|j| !used[y + j][x + i])) {
                    for i in 0..w {
                        for j in 0..h {
                            used[y + j][x + i] = true;
                        }
                    }
                    placed = Some((x as u8, y as u8));
                    rows = rows.max((y + h) as u8);
                    break 'search;
                }
            }
        }
        out.push(placed.unwrap_or((0, 0)));
    }
    (out, rows)
}

#[derive(Clone, Debug, PartialEq)]
pub enum CcHit {
    Tile(Kind),
    Slider(Kind, f32),
    MediaPrev,
    MediaPlay,
    MediaNext,
    Settings,
    Power,
    ToggleEdit,
    Reset,
    Add(Kind),
    Remove(usize),
    Resize(usize),
    DragStart(usize, f32, f32),
    Outside,
    Chrome,
}

pub struct Layout {
    pub panel: Rect,
    pub grid: Rect,
    pub btn_settings: Rect,
    pub btn_edit: Rect,
    pub btn_power: Rect,
    pub reset: Rect,
    pub cells: Vec<Rect>,
    pub adds: Vec<(Kind, Rect)>,
    pub cell_w: f32,
    pub gap: f32,
    pub row_h: f32,
}

const PILL_FONT: f32 = 12.0;

pub fn layout_for(screen: Rect, scale: f32, cc: &ControlCenter, text: Option<&TextEngine>) -> Layout {
    let s = scale;
    let w = (392.0 * s).min(screen.w * 0.94);
    let pad = 16.0 * s;
    let gap = 8.0 * s;
    let row_h = 66.0 * s;
    let head_h = 38.0 * s;
    let grid_w = w - pad * 2.0;
    let cell_w = (grid_w - gap * 3.0) / 4.0;
    let (pos, rows) = pack(&cc.items);
    let rows = rows as f32;
    let grid_h = rows * row_h + (rows - 1.0).max(0.0) * gap;
    let px = screen.right() - w - 12.0 * s;
    let py = screen.y + 52.0 * s;
    let gx = px + pad;
    let gy = py + pad + head_h + 12.0 * s;
    let cells = cc
        .items
        .iter()
        .zip(pos.iter())
        .map(|(it, (cx, cy))| {
            Rect::new(
                gx + *cx as f32 * (cell_w + gap),
                gy + *cy as f32 * (row_h + gap),
                it.w as f32 * cell_w + (it.w as f32 - 1.0) * gap,
                it.h as f32 * row_h + (it.h as f32 - 1.0) * gap,
            )
        })
        .collect();

    // "+ Kind" pills for everything not on the grid (edit mode only).
    let mut adds = Vec::new();
    let mut add_h = 0.0;
    if cc.editing {
        let ph = 32.0 * s;
        let mut x = 0.0;
        let mut y = 0.0;
        for k in ALL {
            if cc.present(k) {
                continue;
            }
            let label_w = text.map_or(60.0 * s, |t| t.measure(k.label(), 1, PILL_FONT * s));
            let pw = label_w + 36.0 * s;
            if x > 0.0 && x + pw > grid_w {
                x = 0.0;
                y += ph + 6.0 * s;
            }
            adds.push((k, Rect::new(gx + x, gy + grid_h + 12.0 * s + y, pw, ph)));
            x += pw + 6.0 * s;
        }
        if !adds.is_empty() {
            add_h = 12.0 * s + y + ph;
        }
    }
    let panel = Rect::new(px, py, w, pad + head_h + 12.0 * s + grid_h + add_h + pad);

    let bw = 44.0 * s;
    let by = py + pad;
    let bx = px + w - pad - bw * 3.0 - 6.0 * s;
    let btn_settings = Rect::new(bx, by, bw, head_h);
    let btn_edit = Rect::new(bx + bw + 3.0 * s, by, bw, head_h);
    let btn_power = Rect::new(bx + (bw + 3.0 * s) * 2.0, by, bw, head_h);
    let rw = text.map_or(80.0 * s, |t| t.measure("Reset", 1, PILL_FONT * s)) + 28.0 * s;
    let reset = Rect::new(bx - 8.0 * s - rw, by + (head_h - 32.0 * s) * 0.5, rw, 32.0 * s);
    Layout {
        panel,
        grid: Rect::new(gx, gy, grid_w, grid_h),
        btn_settings,
        btn_edit,
        btn_power,
        reset,
        cells,
        adds,
        cell_w,
        gap,
        row_h,
    }
}

/// Fraction along a horizontal slider; the 58 px pill is inset like Glitter's.
pub fn slider_value(cell: Rect, x: f32) -> f32 {
    let inset = cell.h * 0.09;
    ((x - cell.x - inset) / (cell.w - inset * 2.0).max(1.0)).clamp(0.0, 1.0)
}

fn slider_rect(cell: Rect, scale: f32) -> Rect {
    let h = (60.0 * scale).min(cell.h);
    Rect::new(cell.x, cell.y + (cell.h - h) * 0.5, cell.w, h)
}

fn media_buttons(cell: Rect, scale: f32) -> [Rect; 3] {
    let d = 44.0 * scale;
    let wide = 68.0 * scale;
    let gap = 10.0 * scale;
    let total = d * 2.0 + wide + gap * 2.0;
    let cy = cell.bottom() - 14.0 * scale - d;
    let x0 = cell.x + (cell.w - total) * 0.5;
    [
        Rect::new(x0, cy, d, d),
        Rect::new(x0 + d + gap, cy, wide, d),
        Rect::new(x0 + d + gap + wide + gap, cy, d, d),
    ]
}

fn remove_badge(cell: Rect, scale: f32) -> Rect {
    let d = 24.0 * scale;
    Rect::new(cell.x - 4.0 * scale, cell.y - 4.0 * scale, d, d)
}

fn resize_handle(cell: Rect, scale: f32) -> Rect {
    let d = 30.0 * scale;
    Rect::new(cell.right() - d, cell.bottom() - d, d, d)
}

pub fn hit(cc: &ControlCenter, l: &Layout, scale: f32, x: f32, y: f32) -> CcHit {
    if !l.panel.contains(x, y) {
        return CcHit::Outside;
    }
    if l.btn_settings.contains(x, y) {
        return CcHit::Settings;
    }
    if l.btn_edit.contains(x, y) {
        return CcHit::ToggleEdit;
    }
    if l.btn_power.contains(x, y) {
        return CcHit::Power;
    }
    if cc.editing {
        if l.reset.contains(x, y) {
            return CcHit::Reset;
        }
        for (k, r) in &l.adds {
            if r.contains(x, y) {
                return CcHit::Add(*k);
            }
        }
        for (i, (it, cell)) in cc.items.iter().zip(l.cells.iter()).enumerate() {
            if remove_badge(*cell, scale).contains(x, y) {
                return CcHit::Remove(i);
            }
            if it.kind.sizes().len() > 1 && resize_handle(*cell, scale).contains(x, y) {
                return CcHit::Resize(i);
            }
            if cell.contains(x, y) {
                return CcHit::DragStart(i, x - cell.x, y - cell.y);
            }
        }
        return CcHit::Chrome;
    }
    for (it, cell) in cc.items.iter().zip(l.cells.iter()) {
        if !cell.contains(x, y) {
            continue;
        }
        return match it.kind {
            Kind::Bright | Kind::Vol => CcHit::Slider(it.kind, slider_value(*cell, x)),
            Kind::Media => {
                let b = media_buttons(*cell, scale);
                if b[0].contains(x, y) {
                    CcHit::MediaPrev
                } else if b[1].contains(x, y) {
                    CcHit::MediaPlay
                } else if b[2].contains(x, y) {
                    CcHit::MediaNext
                } else {
                    CcHit::Chrome
                }
            }
            k => CcHit::Tile(k),
        };
    }
    CcHit::Chrome
}

/// Index of the grid cell under (x, y), for drop targets.
pub fn cell_at(l: &Layout, x: f32, y: f32) -> Option<usize> {
    l.cells.iter().position(|c| c.contains(x, y))
}

pub fn value_label(config: &Config, kind: Kind, online: bool, cc: &ControlCenter) -> String {
    match kind {
        Kind::Wifi => if online { "Connected".into() } else { "Off".into() },
        Kind::Bt => on_off(cc.bt_on),
        Kind::Mute => on_off(cc.muted),
        Kind::Theme => match config.theme.mode {
            ModeSetting::Dark => "Dark".into(),
            ModeSetting::Light => "Light".into(),
            ModeSetting::Auto => "Auto".into(),
        },
        Kind::Anim => on_off(config.theme.animations),
        Kind::Floating => on_off(config.bars.first().map_or(false, |b| b.floating)),
        Kind::Autohide => on_off(config.bars.first().map_or(false, |b| b.autohide)),
        Kind::Layout => config.window_mode.name().to_string(),
        Kind::Lock | Kind::Shot => String::new(),
        _ => String::new(),
    }
}

fn is_on(cc: &ControlCenter, ctx: &Ctx, kind: Kind) -> bool {
    let c = ctx.config;
    match kind {
        Kind::Wifi => ctx.online,
        Kind::Bt => cc.bt_on,
        Kind::Mute => cc.muted || ctx.volume <= 0.001,
        Kind::Theme => c.theme.mode == ModeSetting::Dark,
        Kind::Anim => c.theme.animations,
        Kind::Floating => c.bars.first().map_or(false, |b| b.floating),
        Kind::Autohide => c.bars.first().map_or(false, |b| b.autohide),
        _ => false,
    }
}

fn on_off(on: bool) -> String {
    if on { "On".into() } else { "Off".into() }
}

/// Settings row a tile flips, when it is a plain config toggle.
pub fn row_kind(kind: Kind) -> Option<RowKind> {
    Some(match kind {
        Kind::Theme => RowKind::ThemeMode,
        Kind::Anim => RowKind::Animations,
        Kind::Floating => RowKind::BarFloating,
        Kind::Autohide => RowKind::BarAutohide,
        Kind::Layout => RowKind::WindowMode,
        _ => return None,
    })
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    cc: &ControlCenter,
    ctx: &Ctx,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !cc.visible() {
        return;
    }
    let s = scale;
    let p = cc.spring.position;
    let fade = ease_out_cubic(p);
    let dy = (1.0 - p.min(1.0)) * -14.0 * s;
    let l0 = layout_for(screen, s, cc, Some(text));
    let shift = |r: Rect| Rect::new(r.x, r.y + dy, r.w, r.h);
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * fade);
    let r = &theme.roles;
    let icon_w: IconWeight = ctx.config.theme.icon_weight;

    let panel = shift(l0.panel);
    let corner = (32.0 * s).min(panel.h * 0.5);
    scene.push_shadow_off(panel, 10.0 * s, corner, Color::BLACK.with_alpha(0.30 * fade), 24.0 * s);
    scene.push_glass(panel, corner, crate::panel_glass(theme, r.container, 0.96 * fade));

    // ---- header buttons: segmented round buttons like Glitter's RoundBtn ----
    let big = 19.0 * s;
    let small = 6.0 * s;
    let seg = |_rect: Rect, first: bool, last: bool| Corners {
        tl: if first { big } else { small },
        bl: if first { big } else { small },
        tr: if last { big } else { small },
        br: if last { big } else { small },
    };
    let btn_bg = a(r.container_low.with_alpha(0.7));
    let ib = |scene: &mut Scene, text: &mut TextEngine, rect: Rect, ch: char, col: Color| {
        let d = 22.0 * s;
        let area = Rect::new(rect.x + (rect.w - d) * 0.5, rect.y + (rect.h - d) * 0.5, d, d);
        iconfont::draw(scene, text, area, ch, icon_w, col);
    };
    if cc.editing {
        let reset = shift(l0.reset);
        scene.push_solid(reset, reset.h * 0.5, btn_bg);
        quads.clear();
        let tw = text.measure("Reset", 1, PILL_FONT * s);
        text.layout("Reset", 1, PILL_FONT * s, reset.x + (reset.w - tw) * 0.5, reset.y + reset.h * 0.5 + 4.5 * s, a(r.on_surface), quads);
        scene.push_text(quads, Some(reset));
    }
    let bs = shift(l0.btn_settings);
    let be = shift(l0.btn_edit);
    let bp = shift(l0.btn_power);
    scene.push_solid_corners(bs, seg(bs, true, false), btn_bg);
    ib(scene, text, bs, glyph::GEAR, a(r.on_surface));
    let edit_bg = if cc.editing { a(r.primary) } else { btn_bg };
    scene.push_solid_corners(be, seg(be, false, false), edit_bg);
    ib(scene, text, be, if cc.editing { glyph::CHECK } else { glyph::PENCIL }, a(if cc.editing { r.on_primary } else { r.on_surface }));
    scene.push_solid_corners(bp, seg(bp, false, true), btn_bg);
    ib(scene, text, bp, glyph::POWER, a(r.on_surface));

    // ---- grid ----
    let carried = match cc.drag {
        Drag::Tile { from, moved: true, .. } => Some(from),
        _ => None,
    };
    for (i, (it, cell0)) in cc.items.iter().zip(l0.cells.iter()).enumerate() {
        let mut cell = shift(*cell0);
        if cc.pressed == Some(it.kind) && !cc.editing {
            let k = 0.03;
            cell = Rect::new(cell.x + cell.w * k * 0.5, cell.y + cell.h * k * 0.5, cell.w * (1.0 - k), cell.h * (1.0 - k));
        }
        if cc.editing && carried != Some(i) {
            // iOS-style jiggle, but a slow float: each tile bobs and sways on
            // its own phase, so the grid never moves in lockstep.
            let ph = cc.phase + i as f32 * 1.7;
            let k = 1.0 - 0.025;
            cell = Rect::new(
                cell.x + (ph * 0.7).sin() * 0.9 * s + cell.w * (1.0 - k) * 0.5,
                cell.y + ph.sin() * 1.8 * s + cell.h * (1.0 - k) * 0.5,
                cell.w * k,
                cell.h * k,
            );
        }
        let dim = if carried == Some(i) { 0.25 } else { 1.0 };
        paint_cell(cc, ctx, theme, text, quads, scene, *it, cell, s, icon_w, fade * dim);
        if cc.editing && carried != Some(i) {
            paint_edit_marks(theme, text, scene, *it, cell, s, icon_w, fade);
        }
    }
    // Carried tile follows the pointer above everything else.
    if let Drag::Tile { from, x, y, ox, oy, moved: true } = cc.drag {
        if let (Some(it), Some(c)) = (cc.items.get(from), l0.cells.get(from)) {
            let cell = Rect::new(x - ox, y - oy + dy, c.w, c.h);
            scene.push_shadow_off(cell, 6.0 * s, 26.0 * s, Color::BLACK.with_alpha(0.3 * fade), 14.0 * s);
            paint_cell(cc, ctx, theme, text, quads, scene, *it, cell, s, icon_w, fade * 0.96);
        }
    }

    // ---- add pills ----
    for (k, rect0) in &l0.adds {
        let rect = shift(*rect0);
        scene.push_solid(rect, rect.h * 0.5, a(r.container_low.with_alpha(0.7)));
        quads.clear();
        text.layout(&format!("+ {}", k.label()), 1, PILL_FONT * s, rect.x + 16.0 * s, rect.y + rect.h * 0.5 + 4.5 * s, a(r.on_surface), quads);
        scene.push_text(quads, Some(rect));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_cell(
    cc: &ControlCenter,
    ctx: &Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    it: Item,
    cell: Rect,
    s: f32,
    icon_w: IconWeight,
    alpha: f32,
) {
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha);
    let off_bg = r.container_low.with_alpha(0.55);
    match it.kind {
        Kind::Bright | Kind::Vol => {
            // Material 3 Expressive slider: tall pill split in two by a thin
            // handle with a gap on both sides; the inner ends are nearly
            // square (4 px) and the outer ends fully round.
            let track = slider_rect(cell, s);
            let v = match it.kind {
                Kind::Bright => cc.bright,
                _ => cc.vol_drag.unwrap_or(ctx.volume),
            }
            .clamp(0.0, 1.0);
            let full = track.h * 0.5;
            let inner = full; // inner ends as round as the outer ones
            let gap = 6.0 * s;
            let inset = cell.h * 0.09;
            let hx = track.x + inset + v * (track.w - inset * 2.0);
            let ax = hx - gap;
            let bx = hx + gap;
            let act_w = ax - track.x;
            if act_w > 2.0 * s {
                let c = Corners::uniform(track.h * 0.3);
                scene.push_solid_corners(Rect::new(track.x, track.y, act_w, track.h), c, a(r.primary));
            }
            let rest_w = track.right() - bx;
            if rest_w > 2.0 * s {
                let c = Corners { tl: inner, bl: inner, tr: full, br: full };
                scene.push_solid_corners(Rect::new(bx, track.y, rest_w, track.h), c, a(r.secondary_container.with_alpha(0.55)));
                if rest_w > 28.0 * s {
                    let dot = 5.0 * s;
                    scene.push_solid(Rect::new(track.right() - 16.0 * s, track.y + (track.h - dot) * 0.5, dot, dot), dot * 0.5, a(r.primary));
                }
            }
            let hw = 5.0 * s;
            let hh = track.h + 8.0 * s;
            scene.push_solid(Rect::new(hx - hw * 0.5, track.y - 4.0 * s, hw, hh), hw * 0.5, a(r.primary));
            let on_active = act_w > 46.0 * s;
            let col = if on_active { r.on_primary } else { r.on_secondary_container };
            let d = 24.0 * s;
            let area = Rect::new(track.x + 17.0 * s, track.y + (track.h - d) * 0.5, d, d);
            iconfont::draw(scene, text, area, it.kind.glyph(false, v), icon_w, a(col));
        }
        Kind::Media => paint_media(cc, ctx, theme, text, quads, scene, cell, s, icon_w, alpha),
        k => {
            let t = cc.on_t[idx(k)];
            let radius_off = cell.h * 0.5;
            let radius_on = (26.0 * s).min(cell.h * 0.5);
            let rad = radius_off + (radius_on - radius_off) * t;
            let bg = off_bg.mix(r.primary, t);
            scene.push_solid(cell, rad, a(bg));
            let on = is_on(cc, ctx, k);
            let fg = r.on_surface.mix(r.on_primary, t);
            let fg2 = r.on_surface_variant.mix(r.on_primary, t);
            if it.w >= 2 {
                let d = 44.0 * s;
                let disc = Rect::new(cell.x + 14.0 * s, cell.y + (cell.h - d) * 0.5, d, d);
                let disc_bg = r.container.with_alpha(0.6).mix(Color::BLACK.with_alpha(0.16), t);
                scene.push_solid(disc, d * 0.5, a(disc_bg));
                let ia = 24.0 * s;
                let area = Rect::new(disc.x + (d - ia) * 0.5, disc.y + (d - ia) * 0.5, ia, ia);
                iconfont::draw(scene, text, area, k.glyph(on, ctx.volume), icon_w, a(fg));
                let sub = value_label(ctx.config, k, ctx.online, cc);
                let tx = disc.right() + 12.0 * s;
                let max_w = cell.right() - tx - 10.0 * s;
                quads.clear();
                let (ly, sy) = if sub.is_empty() { (cell.y + cell.h * 0.5 + 5.0 * s, 0.0) } else { (cell.y + cell.h * 0.5 - 2.0 * s, cell.y + cell.h * 0.5 + 15.0 * s) };
                let _ = max_w;
                text.layout(k.label(), 1, 14.0 * s, tx, ly, a(fg), quads);
                if !sub.is_empty() {
                    text.layout(&sub, 0, 12.0 * s, tx, sy, a(fg2), quads);
                }
                scene.push_text(quads, Some(cell));
            } else {
                let ia = 26.0 * s;
                let area = Rect::new(cell.x + (cell.w - ia) * 0.5, cell.y + (cell.h - ia) * 0.5, ia, ia);
                iconfont::draw(scene, text, area, k.glyph(on, ctx.volume), icon_w, a(fg));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_media(
    cc: &ControlCenter,
    ctx: &Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    cell: Rect,
    s: f32,
    icon_w: IconWeight,
    alpha: f32,
) {
    let _ = cc;
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha);
    scene.push_solid(cell, 26.0 * s, a(r.container_low.with_alpha(0.55)));
    let m = ctx.media;
    let empty = m.is_empty();
    let dim = if empty { 0.45 } else { 1.0 };
    quads.clear();
    if empty {
        // Centred hint instead of a left-aligned "Nothing playing" that
        // looked like a broken title.
        let d = 40.0 * s;
        let top = cell.y + 16.0 * s;
        let disc = Rect::new(cell.x + (cell.w - d) * 0.5, top, d, d);
        scene.push_solid(disc, d * 0.5, a(r.container.with_alpha(0.6)));
        let ia = 22.0 * s;
        iconfont::draw(scene, text, Rect::new(disc.x + (d - ia) * 0.5, disc.y + (d - ia) * 0.5, ia, ia), glyph::MUSIC_NOTES, icon_w, a(r.on_surface_variant));
        let msg = "Nothing playing";
        let w = text.measure(msg, 0, 12.0 * s);
        text.layout(msg, 0, 12.0 * s, cell.x + (cell.w - w) * 0.5, disc.bottom() + 16.0 * s, a(r.on_surface_variant), quads);
        scene.push_text(quads, Some(cell));
    } else {
        text.layout(&clip_text(text, &m.title, 1, 15.0 * s, cell.w - 36.0 * s), 1, 15.0 * s, cell.x + 18.0 * s, cell.y + 28.0 * s, a(r.on_surface), quads);
        if !m.artist.is_empty() {
            text.layout(&clip_text(text, &m.artist, 0, 12.0 * s, cell.w - 36.0 * s), 0, 12.0 * s, cell.x + 18.0 * s, cell.y + 47.0 * s, a(r.on_surface_variant), quads);
        }
        scene.push_text(quads, Some(cell));
        let bar = Rect::new(cell.x + 18.0 * s, cell.y + 58.0 * s, cell.w - 36.0 * s, 4.0 * s);
        scene.push_solid(bar, bar.h * 0.5, a(r.container_high));
        let pw = (bar.w * m.progress.clamp(0.0, 1.0)).max(if m.progress > 0.0 { bar.h } else { 0.0 });
        if pw > 0.0 {
            scene.push_solid(Rect::new(bar.x, bar.y, pw, bar.h), bar.h * 0.5, a(r.primary));
        }
    }
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha * dim);
    let b = media_buttons(cell, s);
    let ia = 22.0 * s;
    let center = |rect: Rect| Rect::new(rect.x + (rect.w - ia) * 0.5, rect.y + (rect.h - ia) * 0.5, ia, ia);
    scene.push_solid(b[0], b[0].h * 0.5, a(r.container.with_alpha(0.6)));
    iconfont::draw(scene, text, center(b[0]), glyph::SKIP_BACK, icon_w, a(r.on_surface));
    scene.push_solid(b[1], b[1].h * 0.5, a(r.primary));
    iconfont::draw(scene, text, center(b[1]), if m.playing { glyph::PAUSE } else { glyph::PLAY }, icon_w, a(r.on_primary));
    scene.push_solid(b[2], b[2].h * 0.5, a(r.container.with_alpha(0.6)));
    iconfont::draw(scene, text, center(b[2]), glyph::SKIP_FORWARD, icon_w, a(r.on_surface));
}

fn clip_text(text: &TextEngine, s: &str, font: u8, px: f32, max_w: f32) -> String {
    if text.measure(s, font, px) <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut t = out.clone();
        t.push(ch);
        t.push('…');
        if text.measure(&t, font, px) > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_edit_marks(
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
    it: Item,
    cell: Rect,
    s: f32,
    icon_w: IconWeight,
    fade: f32,
) {
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * fade);
    let badge = remove_badge(cell, s);
    scene.push_solid(badge, badge.h * 0.5, a(r.error_container));
    let d = 14.0 * s;
    iconfont::draw(
        scene,
        text,
        Rect::new(badge.x + (badge.w - d) * 0.5, badge.y + (badge.h - d) * 0.5, d, d),
        glyph::MINUS,
        icon_w,
        a(r.on_error_container),
    );
    if it.kind.sizes().len() > 1 {
        let h = resize_handle(cell, s);
        let g = Rect::new(h.right() - 18.0 * s, h.bottom() - 18.0 * s, 12.0 * s, 12.0 * s);
        scene.push_solid(g, 4.0 * s, a(r.on_surface.with_alpha(0.55)));
    }
}

/// Next allowed size for a tile (edit-mode resize handle).
pub fn next_size(item: Item) -> Item {
    let sizes = item.kind.sizes();
    let i = sizes.iter().position(|s| *s == (item.w, item.h)).unwrap_or(0);
    let (w, h) = sizes[(i + 1) % sizes.len()];
    Item { w, h, ..item }
}

pub fn add_item(cc: &mut ControlCenter, kind: Kind) {
    if !cc.present(kind) {
        cc.items.push(Item::new(kind));
    }
}

/// Move item `from` so that it takes the slot of item `to`.
pub fn reorder(cc: &mut ControlCenter, from: usize, to: usize) {
    if from == to || from >= cc.items.len() || to >= cc.items.len() {
        return;
    }
    let it = cc.items.remove(from);
    cc.items.insert(to, it);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_packs_in_four_columns() {
        let (pos, rows) = pack(&default_items());
        assert_eq!(pos[0], (0, 0));
        assert_eq!(pos[1], (2, 0));
        assert_eq!(pos[2], (0, 1));
        assert!(rows >= 6);
        let items = default_items();
        for (i, a) in items.iter().enumerate() {
            for (j, b) in items.iter().enumerate().skip(i + 1) {
                let (ax, ay) = pos[i];
                let (bx, by) = pos[j];
                let overlap = ax < bx + b.w && bx < ax + a.w && ay < by + b.h && by < ay + a.h;
                assert!(!overlap, "{:?} overlaps {:?}", a.kind, b.kind);
            }
        }
    }

    #[test]
    fn layout_hits() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let cc = ControlCenter::default();
        let l = layout_for(screen, 1.0, &cc, None);
        assert!((l.panel.w - 392.0).abs() < 0.01);
        assert_eq!(hit(&cc, &l, 1.0, 1.0, 1.0), CcHit::Outside);
        let c = l.cells[0];
        assert_eq!(hit(&cc, &l, 1.0, c.x + 2.0, c.y + 2.0), CcHit::Tile(Kind::Wifi));
        let c = l.cells.iter().zip(cc.items.iter()).find(|(_, i)| i.kind == Kind::Vol).unwrap().0;
        match hit(&cc, &l, 1.0, c.x + c.w * 0.5, c.y + c.h * 0.5) {
            CcHit::Slider(Kind::Vol, v) => assert!((v - 0.5).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert_eq!(hit(&cc, &l, 1.0, l.btn_power.x + 3.0, l.btn_power.y + 3.0), CcHit::Power);
    }

    #[test]
    fn items_round_trip() {
        let s = serialize_items(&default_items());
        assert_eq!(parse_items(&s).unwrap(), default_items());
        assert!(parse_items("wifi:3x3").is_none());
        assert!(parse_items("bogus:1x1").is_none());
    }

    #[test]
    fn edit_helpers() {
        let mut cc = ControlCenter::default();
        let n = cc.items.len();
        cc.items.retain(|i| i.kind != Kind::Shot);
        add_item(&mut cc, Kind::Shot);
        assert_eq!(cc.items.len(), n + 1);
        reorder(&mut cc, 0, 3);
        assert_eq!(cc.items[3].kind, Kind::Wifi);
        assert_eq!(next_size(Item { kind: Kind::Wifi, w: 2, h: 1 }).w, 1);
    }
}
