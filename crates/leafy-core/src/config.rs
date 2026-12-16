//! Configuration: one human-editable file, parsed without dependencies.
//!
//! Syntax is deliberately boring (INI-like, TOML-flavoured values):
//!
//! ```ini
//! [theme]
//! seed = "#7c9cff"
//! mode = dark
//! variant = expressive
//! animations = true
//! font = "Inter"
//!
//! [glass]
//! blur_radius = 24
//! refraction = 0.35
//! dispersion = 0.06
//! thickness = 12
//!
//! [bar.main]
//! edge = top
//! depth = 40
//! floating = true
//! start = launcher, workspaces
//! center = clock
//! end = media, tray, battery
//!
//! [bar.main.widget.clock]
//! format = "%H:%M"
//! seconds = false
//! ```
//!
//! Unknown keys and sections are preserved verbatim, so a config written by a
//! newer LeafyUI keeps working when an older binary rewrites it. There is no
//! include mechanism and no scripting: reload is a full re-parse in <1 ms.

use crate::color::{Color, Mode, Variant};
use crate::glass::Glass;
use crate::layout::{Align, BarSpec, Edge, Length, Role, Size, WidgetSpec, Zone};
use crate::output::{OutputSettings, Rotation};
use crate::state::{WindowMode, WindowStyle};
use crate::wallpaper::{Wallpaper, WallpaperEffect};
use std::fmt::Write as _;
use std::path::Path;

/// A parsed value. Scalar-first on purpose: configs are read constantly and
/// written rarely, so tiny allocations beat a DOM.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    List(Vec<String>),
    /// An unparseable or empty value, kept for round-tripping.
    Raw(String),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Raw(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Value::Num(n) => Some(*n as f32),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_f32().map(|v| v.max(0.0) as u32)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Num(n) => Some(*n != 0.0),
            Value::Str(s) => match s.as_str() {
                "true" | "yes" | "on" | "1" => Some(true),
                "false" | "no" | "off" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_list(&self) -> Vec<String> {
        match self {
            Value::List(v) => v.clone(),
            Value::Str(s) | Value::Raw(s) => split_list(s),
            Value::Num(n) => vec![n.to_string()],
            Value::Bool(b) => vec![b.to_string()],
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(|p| p.trim().trim_matches('"').trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// One `[section]` with its ordered keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub name: String,
    pub keys: Vec<(String, Value)>,
}

impl Section {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.keys.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if let Some(slot) = self.keys.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            self.keys.push((key.to_string(), value));
        }
    }
}

/// Whole document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub sections: Vec<Section>,
}

impl Doc {
    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.name == name)
    }

    pub fn section_mut(&mut self, name: &str) -> &mut Section {
        if let Some(i) = self.sections.iter().position(|s| s.name == name) {
            return &mut self.sections[i];
        }
        self.sections.push(Section {
            name: name.to_string(),
            keys: Vec::new(),
        });
        self.sections.last_mut().unwrap()
    }

    /// Remove a section, returning whether it existed.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.sections.len();
        self.sections.retain(|s| s.name != name);
        before != self.sections.len()
    }

    pub fn parse(text: &str) -> Result<Doc, ParseError> {
        let mut doc = Doc::default();
        // Implicit global section for keys before the first header.
        let mut current = Section {
            name: String::new(),
            keys: Vec::new(),
        };
        for (lineno, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let name = rest
                    .strip_suffix(']')
                    .ok_or(ParseError {
                        line: lineno + 1,
                        msg: "unterminated section header".into(),
                    })?
                    .trim();
                if name.is_empty() {
                    return Err(ParseError {
                        line: lineno + 1,
                        msg: "empty section name".into(),
                    });
                }
                if !current.keys.is_empty() || !current.name.is_empty() {
                    doc.sections.push(std::mem::take(&mut current));
                }
                current = Section {
                    name: name.to_string(),
                    keys: Vec::new(),
                };
                continue;
            }
            let (key, value) = split_assignment(line).ok_or(ParseError {
                line: lineno + 1,
                msg: format!("expected `key = value`, got `{line}`"),
            })?;
            if key.is_empty() {
                return Err(ParseError {
                    line: lineno + 1,
                    msg: "empty key".into(),
                });
            }
            current.keys.retain(|(k, _)| k.as_str() != key);
            current.keys.push((key.to_string(), parse_value(value)));
        }
        if !current.keys.is_empty() || !current.name.is_empty() {
            doc.sections.push(current);
        }
        Ok(doc)
    }

    pub fn to_string(&self) -> String {
        let mut out = String::with_capacity(2048);
        for (index, section) in self.sections.iter().enumerate() {
            if index > 0 || !section.name.is_empty() {
                if !section.name.is_empty() {
                    let _ = writeln!(out, "[{}]", section.name);
                }
            }
            for (key, value) in &section.keys {
                let _ = writeln!(out, "{} = {}", key, format_value(value));
            }
            if index + 1 < self.sections.len() {
                out.push('\n');
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for ParseError {}

fn strip_comment(line: &str) -> &str {
    let mut in_quote = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if in_quote => escaped = true,
            '"' => in_quote = !in_quote,
            '#' | ';' if !in_quote => return &line[..i],
            _ => {}
        }
    }
    line
}

fn split_assignment(line: &str) -> Option<(&str, &str)> {
    let mut in_quote = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if in_quote => escaped = true,
            '"' => in_quote = !in_quote,
            '=' if !in_quote => {
                return Some((line[..i].trim(), line[i + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

fn parse_value(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.is_empty() {
        return Value::Raw(String::new());
    }
    if (raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2)
        || (raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2)
    {
        let inner = &raw[1..raw.len() - 1];
        return Value::Str(unescape(inner));
    }
    match raw {
        "true" | "yes" | "on" => return Value::Bool(true),
        "false" | "no" | "off" => return Value::Bool(false),
        _ => {}
    }
    if let Ok(n) = raw.parse::<f64>() {
        return Value::Num(n);
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        return Value::List(split_list(&raw[1..raw.len() - 1]));
    }
    if raw.contains(',') {
        return Value::List(split_list(raw));
    }
    Value::Str(raw.to_string())
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.:/%+@".contains(c))
    {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn format_value(v: &Value) -> String {
    match v {
        Value::Str(s) => quote(s),
        Value::Raw(s) => s.clone(),
        Value::Num(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                // Trim trailing noise from f32 round-trips.
                format!("{n:.6}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            }
        }
        Value::Bool(b) => b.to_string(),
        Value::List(items) => items
            .iter()
            .map(|i| quote(i))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

// ---------------------------------------------------------------------------
// Typed configuration
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeSetting {
    Light,
    Dark,
    Auto,
}

impl ModeSetting {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "light" => ModeSetting::Light,
            "dark" => ModeSetting::Dark,
            "auto" => ModeSetting::Auto,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            ModeSetting::Light => "light",
            ModeSetting::Dark => "dark",
            ModeSetting::Auto => "auto",
        }
    }
}

/// Phosphor icon weight for the shell's flat icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconWeight {
    /// Solid glyphs (default).
    Fill,
    /// Bold strokes.
    Bold,
}

impl IconWeight {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "bold" => Some(IconWeight::Bold),
            "fill" | "filled" => Some(IconWeight::Fill),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            IconWeight::Fill => "fill",
            IconWeight::Bold => "bold",
        }
    }

    /// Label used by the settings panel.
    pub fn label(self) -> &'static str {
        match self {
            IconWeight::Fill => "Fill",
            IconWeight::Bold => "Bold",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeConfig {
    pub seed: Color,
    /// Follow the wallpaper's dominant colour instead of `seed`.
    pub dynamic: bool,
    pub mode: ModeSetting,
    pub expressive: bool,
    pub font: String,
    pub mono_font: String,
    /// Global corner radius in logical pixels (not a toggle: 0 = sharp,
    /// 32 = very round).
    pub radius: f32,
    /// 0..1 continuous squircle blend: 0 is a plain rounded rectangle,
    /// 1 is the Apple-like superellipse.
    pub smoothing: f32,
    pub animations: bool,
    /// Global scale on top of the output scale, for accessibility.
    pub ui_scale: f32,
    /// 0..1, used when dynamic colour is on.
    pub vividness: f32,
    /// Glitter `Theme.floatGap` (SPEC §2): gap between floating surfaces and
    /// the screen edge. Persisted so a user can widen it in settings.
    pub float_gap: f32,
    /// Glitter `Theme.sharp`: collapses every `Theme.r(v)` to 0 and hides
    /// the black screen corners.
    pub sharp: bool,
    /// Glitter `Theme.tabletMode`: Android-like gesture bar + recents.
    pub tablet_mode: bool,
    /// Show the value (`62%`) next to the OSD slider, not above it.
    /// Off = bare slider, like Android Quick Settings tiles.
    pub osd_percent: bool,
    /// Phosphor icon weight (`.ttf` glyphs) for the bar and the dock.
    pub icon_weight: IconWeight,
    /// Glitter `Theme.musicWave`: the Now Playing progress is the animated
    /// WaveSlide instead of the compact Slide.
    pub music_wave: bool,
    /// Glitter `Theme.gamepad`: run the external pad daemon when enabled.
    pub gamepad: bool,
    /// Glitter `Theme.padSpeed`: pointer speed handed to `glitter-pad.py`.
    pub pad_speed: f32,
    /// Glitter `Theme.padMenu`: pad button opens the launcher menu.
    pub pad_menu: bool,
    /// Glitter `Theme.padPause`: pad button toggles play/pause.
    pub pad_pause: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            seed: Color::rgb(203, 166, 247),
            dynamic: true,
            mode: ModeSetting::Dark,
            expressive: true,
            font: crate::theme::DEFAULT_FONT.to_string(),
            mono_font: crate::theme::DEFAULT_MONO.to_string(),
            radius: 28.0,
            smoothing: 0.8,
            animations: true,
            ui_scale: 1.0,
            vividness: 1.0,
            float_gap: 5.0,
            sharp: false,
            tablet_mode: false,
            osd_percent: true,
            icon_weight: IconWeight::Fill,
            music_wave: true,
            gamepad: false,
            pad_speed: 0.5,
            pad_menu: true,
            pad_pause: true,
        }
    }
}

impl ThemeConfig {
    pub fn mode(&self) -> Mode {
        // `Auto` is resolved by the shell from the solar clock; the config type
        // stays pure so `now` is injected by the caller.
        match self.mode {
            ModeSetting::Light => Mode::Light,
            _ => Mode::Dark,
        }
    }

    pub fn variant(&self) -> Variant {
        if self.expressive {
            Variant::Expressive
        } else {
            Variant::Standard
        }
    }
}

/// Glitter103 `DecorCfg.qml` / `titlebar.conf` + `hypr.conf` subset.
/// Constants are 1:1 with QML defaults; clamps mirror QML `parse()`.
#[derive(Clone, Debug, PartialEq)]
pub struct DecorConfig {
    pub mode: String,   // quickshell | hyprbars | off
    pub side: String,   // left | right
    pub style: String,  // dots | dotsx | icons
    pub compact: u32,   // 0 | 1 | 3 | 5
    pub autohide: bool,
    pub border: f32,    // clamped 0..24
    pub rounding: f32,  // clamped 0..60
    pub dim_inactive: bool,
    pub dim_strength: f32, // 0..0.8
    pub inact_opacity: f32, // 0.4..1
    pub frame_shadow: bool,
}

impl Default for DecorConfig {
    fn default() -> Self {
        Self {
            mode: "quickshell".into(),
            side: "left".into(),
            style: "dots".into(),
            compact: 0,
            autohide: false,
            border: 6.0,
            rounding: 18.0,
            dim_inactive: false,
            dim_strength: 0.25,
            inact_opacity: 1.0,
            frame_shadow: false,
        }
    }
}

impl DecorConfig {
    /// Mirror `DecorCfg.qml` parse(): validate enums and clamp numbers.
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.mode.as_str(), "hyprbars" | "off") { self.mode = "quickshell".into(); }
        if self.side != "right" { self.side = "left".into(); }
        if !matches!(self.style.as_str(), "icons" | "dotsx") { self.style = "dots".into(); }
        if !matches!(self.compact, 1 | 3 | 5) { self.compact = 0; }
        self.border = self.border.round().clamp(0.0, 24.0);
        if !self.border.is_finite() { self.border = 6.0; }
        self.rounding = self.rounding.round().clamp(0.0, 60.0);
        if !self.rounding.is_finite() { self.rounding = 18.0; }
        self.dim_strength = if self.dim_strength.is_finite() { self.dim_strength.clamp(0.0, 0.8) } else { 0.25 };
        self.inact_opacity = if self.inact_opacity.is_finite() { self.inact_opacity.clamp(0.4, 1.0) } else { 1.0 };
        self
    }
    pub fn bar_h(&self) -> f32 { 34.0 }
    pub fn bar_c(&self) -> f32 { 16.0 }
    pub fn live(&self) -> bool { self.mode == "quickshell" }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleConfig {
    pub kind: String,
    pub enabled: bool,
    /// Unload after this many seconds without a subscriber (0 = never).
    pub idle_unload_secs: u32,
    pub interval_ms: u32,
    pub props: Vec<(String, String)>,
}

impl ModuleConfig {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            enabled: true,
            idle_unload_secs: 60,
            interval_ms: 1000,
            props: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyBind {
    pub chord: String,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub decor: DecorConfig,
    pub theme: ThemeConfig,
    pub glass: Glass,
    pub wallpaper: Wallpaper,
    /// Wallpaper image path ("" = procedural field / autodiscover). Kept
    /// outside `Wallpaper` so that struct stays `Copy`.
    pub wallpaper_image: String,
    pub window_mode: WindowMode,
    pub window_style: WindowStyle,
    /// 0 disables trail ghosts, 1 is the strongest. Only costs fill rate while
    /// an animation is actually moving.
    pub motion_blur: f32,
    pub output: OutputSettings,
    pub bars: Vec<BarSpec>,
    pub modules: Vec<ModuleConfig>,
    /// Per-widget property overrides, keyed by `bar_id.widget_id`.
    pub widget_props: Vec<(String, Vec<(String, String)>)>,
    pub keys: Vec<KeyBind>,
    /// Anything not understood, preserved for round-tripping.
    pub extra: Doc,
}

impl Default for Config {
    fn default() -> Self {
        let mut bar = BarSpec::default();
        bar.id = "main".into();
        bar.edge = Edge::Top;
        bar.thickness = 38.0;
        bar.floating = true;
        // Glitter Bar.qml: content starts `floatGap` (5) from the screen edge
        // and segments sit 3px apart, each with its own inner padding.
        bar.margin = crate::layout::Edges::symmetric(5.0, 5.0);
        bar.padding = crate::layout::Edges::symmetric(0.0, 0.0);
        bar.gap = 3.0;
        bar.start = Zone::new(
            Align::Start,
            vec![WidgetSpec::new("workspaces")],
        );
        bar.center = Zone::new(Align::Center, vec![WidgetSpec::new("clock")]);
        bar.end = Zone::new(
            Align::End,
            vec![
                WidgetSpec::new("visualizer"),
                WidgetSpec::new("music"),
                // Glitter right row: status (Wi-Fi, volume, battery) first,
                // then the tray chevron. No launcher/power on the bar.
                WidgetSpec::new("volume"),
                WidgetSpec::new("network"),
                WidgetSpec::new("battery"),
                // Tray is the rightmost chip; power moved into the start
                // menu footer so the bar has no second power button.
                WidgetSpec::new("tray"),
            ],
        );

        let mut dock = BarSpec::default();
        dock.id = "dock".into();
        dock.role = Role::Dock;
        dock.edge = Edge::Bottom;
        dock.thickness = 62.0;
        dock.length = Length::Fit;
        dock.align = Align::Center;
        dock.floating = true;
        // Dodge windows: the dock stays visible on an empty desktop and only
        // slides away when a window actually covers it.
        dock.autohide = true;
        dock.autohide_overlap = true;
        dock.reserve_space = false;
        dock.margin = crate::layout::Edges::symmetric(5.0, 8.0);
        // Glitter dock body: 62 thick with 46px tiles, row width + 28
        // (`Dock.qml`: 14px either side, 8px top/bottom).
        dock.padding = crate::layout::Edges::new(8.0, 14.0, 8.0, 14.0);
        dock.gap = 8.0;
        let mut dock_widget = WidgetSpec::new("dock");
        // Default pinned apps (matched by desktop id/name when present).
        dock_widget.set("pinned", "firefox,org.kde.dolphin,foot,kitty,alacritty,wezterm,gnome-terminal,org.gnome.Nautilus,pcmanfm,thunar");
        dock.center = Zone::new(Align::Center, vec![dock_widget]);

        Self {
            decor: DecorConfig::default(),
            theme: ThemeConfig::default(),
            glass: Glass::default(),
            wallpaper: Wallpaper::default(),
            wallpaper_image: String::new(),
            window_mode: WindowMode::Floating,
            window_style: WindowStyle::Hybrid,
            motion_blur: 0.0,
            output: OutputSettings::default(),
            bars: vec![bar, dock],
            modules: [
                "clock", "battery", "network", "audio", "media", "tray", "power",
            ]
            .iter()
            .map(|k| ModuleConfig::new(k))
            .collect(),
            widget_props: vec![(
                "main.clock".into(),
                vec![
                    ("format".into(), "%H:%M".into()),
                    ("date".into(), "%a, %d %b".into()),
                ],
            )],
            keys: vec![
                KeyBind {
                    chord: "Super+Return".into(),
                    action: "spawn:foot".into(),
                },
                KeyBind {
                    chord: "Super+D".into(),
                    action: "launcher".into(),
                },
                KeyBind {
                    chord: "Super+Q".into(),
                    action: "close".into(),
                },
                KeyBind {
                    chord: "Super+Left".into(),
                    action: "focus:left".into(),
                },
                KeyBind {
                    chord: "Super+Right".into(),
                    action: "focus:right".into(),
                },
                KeyBind {
                    chord: "Super+1..9".into(),
                    action: "workspace".into(),
                },
            ],
            extra: Doc::default(),
        }
    }
}

impl Config {
    pub fn from_doc(doc: &Doc) -> Config {
        let mut cfg = Config::default();

        if let Some(s) = doc.section("decor") {
            let d = &mut cfg.decor;
            if let Some(v) = s.get("mode").and_then(|v| v.as_str()) { d.mode = v.to_string(); }
            if let Some(v) = s.get("side").and_then(|v| v.as_str()) { d.side = v.to_string(); }
            if let Some(v) = s.get("style").and_then(|v| v.as_str()) { d.style = v.to_string(); }
            if let Some(v) = s.get("compact").and_then(|v| v.as_u32()) { d.compact = v; }
            if let Some(v) = s.get("autohide").and_then(|v| v.as_bool()) { d.autohide = v; }
            if let Some(v) = s.get("border").and_then(|v| v.as_f32()) { d.border = v; }
            if let Some(v) = s.get("rounding").and_then(|v| v.as_f32()) { d.rounding = v; }
            if let Some(v) = s.get("dim_inactive").and_then(|v| v.as_bool()) { d.dim_inactive = v; }
            if let Some(v) = s.get("dim_strength").and_then(|v| v.as_f32()) { d.dim_strength = v; }
            if let Some(v) = s.get("inactive_opacity").and_then(|v| v.as_f32()) { d.inact_opacity = v; }
            if let Some(v) = s.get("frame_shadow").and_then(|v| v.as_bool()) { d.frame_shadow = v; }
            cfg.decor = cfg.decor.clone().sanitized();
        }

        if let Some(s) = doc.section("theme") {
            let t = &mut cfg.theme;
            if let Some(v) = s.get("seed").and_then(|v| v.as_str()) {
                if let Some(c) = Color::from_hex(v) {
                    t.seed = c;
                }
            }
            if let Some(v) = s.get("dynamic").and_then(|v| v.as_bool()) {
                t.dynamic = v;
            }
            if let Some(v) = s.get("mode").and_then(|v| v.as_str()) {
                if let Some(m) = ModeSetting::parse(v) {
                    t.mode = m;
                }
            }
            if let Some(v) = s.get("variant").and_then(|v| v.as_str()) {
                t.expressive = v != "standard";
            }
            if let Some(v) = s.get("expressive").and_then(|v| v.as_bool()) {
                t.expressive = v;
            }
            if let Some(v) = s.get("font").and_then(|v| v.as_str()) {
                t.font = v.to_string();
            }
            if let Some(v) = s.get("mono_font").and_then(|v| v.as_str()) {
                t.mono_font = v.to_string();
            }
            if let Some(v) = s.get("animations").and_then(|v| v.as_bool()) {
                t.animations = v;
            }
            if let Some(v) = s
                .get("radius")
                .or_else(|| s.get("corner_radius"))
                .and_then(|v| v.as_f32())
            {
                t.radius = v.clamp(0.0, 64.0);
            }
            if let Some(v) = s
                .get("smoothing")
                .or_else(|| s.get("corner_smoothing"))
                .and_then(|v| v.as_f32())
            {
                t.smoothing = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("ui_scale").and_then(|v| v.as_f32()) {
                t.ui_scale = v.clamp(0.5, 3.0);
            }
            if let Some(v) = s.get("vividness").and_then(|v| v.as_f32()) {
                t.vividness = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("float_gap").and_then(|v| v.as_f32()) {
                t.float_gap = v.clamp(0.0, 64.0);
            }
            if let Some(v) = s.get("sharp").and_then(|v| v.as_bool()) {
                t.sharp = v;
            }
            if let Some(v) = s.get("tablet_mode").and_then(|v| v.as_bool()) {
                t.tablet_mode = v;
            }
            if let Some(v) = s.get("osd_percent").or_else(|| s.get("show_osd_percent")).and_then(|v| v.as_bool()) {
                t.osd_percent = v;
            }
            if let Some(v) = s.get("icon_weight").and_then(|v| v.as_str()) {
                if let Some(w) = IconWeight::parse(v) {
                    t.icon_weight = w;
                }
            }
            if let Some(v) = s.get("music_wave").and_then(|v| v.as_bool()) {
                t.music_wave = v;
            }
            if let Some(v) = s.get("gamepad").and_then(|v| v.as_bool()) {
                t.gamepad = v;
            }
            if let Some(v) = s.get("pad_speed").and_then(|v| v.as_f32()) {
                t.pad_speed = v.clamp(0.0, 4.0);
            }
            if let Some(v) = s.get("pad_menu").and_then(|v| v.as_bool()) {
                t.pad_menu = v;
            }
            if let Some(v) = s.get("pad_pause").and_then(|v| v.as_bool()) {
                t.pad_pause = v;
            }
        }

        if let Some(s) = doc.section("glass") {
            let g = &mut cfg.glass;
            macro_rules! numeric {
                ($field:ident, $key:literal) => {
                    if let Some(v) = s.get($key).and_then(|v| v.as_f32()) {
                        g.$field = v;
                    }
                };
            }
            numeric!(blur_radius, "blur_radius");
            numeric!(refraction, "refraction");
            numeric!(dispersion, "dispersion");
            numeric!(thickness, "thickness");
            numeric!(tint_strength, "tint_strength");
            numeric!(opacity, "opacity");
            numeric!(saturation, "saturation");
            numeric!(brightness, "brightness");
            numeric!(contrast, "contrast");
            numeric!(noise, "noise");
            numeric!(edge_softness, "edge_softness");
            numeric!(squircle, "squircle");
            numeric!(border, "border");
            if let Some(v) = s.get("gpu_backdrop").and_then(|v| v.as_bool()) {
                g.gpu_backdrop = v;
            }
            if let Some(v) = s.get("blur_passes").and_then(|v| v.as_u32()) {
                g.blur_passes = v.min(255) as u8;
            }
            if let Some(v) = s.get("tint").and_then(|v| v.as_str()) {
                if let Some(c) = Color::from_hex(v) {
                    g.tint = [c.r, c.g, c.b];
                }
            }
            cfg.glass = cfg.glass.sanitized();
        }

        if let Some(s) = doc.section("wallpaper") {
            if let Some(v) = s.get("effect").and_then(|v| v.as_str()) {
                if let Some(effect) = WallpaperEffect::parse(v) {
                    cfg.wallpaper.effect = effect;
                }
            }
            if let Some(v) = s.get("tint").and_then(|v| v.as_str()) {
                if let Some(c) = Color::from_hex(v) {
                    cfg.wallpaper.tint = c;
                }
            }
            if let Some(v) = s.get("speed").and_then(|v| v.as_f32()) {
                cfg.wallpaper.speed = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("intensity").and_then(|v| v.as_f32()) {
                cfg.wallpaper.intensity = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("scale").and_then(|v| v.as_f32()) {
                cfg.wallpaper.scale = v.clamp(0.2, 8.0);
            }
            if let Some(v) = s.get("pointer_ripples").and_then(|v| v.as_bool()) {
                cfg.wallpaper.pointer_ripples = v;
            }
            if let Some(v) = s.get("image").and_then(|v| v.as_str()) {
                cfg.wallpaper_image = v.trim().to_string();
            }
        }

        if let Some(s) = doc.section("animations") {
            if let Some(v) = s.get("window_style").and_then(|v| v.as_str()) {
                if let Some(style) = WindowStyle::parse(v) {
                    cfg.window_style = style;
                }
            }
            if let Some(v) = s.get("motion_blur").and_then(|v| v.as_f32()) {
                cfg.motion_blur = v.clamp(0.0, 1.0);
            }
        }

        if let Some(s) = doc.section("output") {
            if let Some(v) = s.get("rotation").and_then(|v| v.as_str()) {
                if let Some(rotation) = Rotation::parse(v) {
                    cfg.output.rotation = rotation;
                }
            }
            if let Some(v) = s.get("auto_rotate").and_then(|v| v.as_bool()) {
                cfg.output.auto_rotate = v;
            }
            if let Some(v) = s.get("hysteresis_deg").and_then(|v| v.as_f32()) {
                cfg.output.hysteresis_deg = v.clamp(0.0, 30.0);
            }
            if let Some(v) = s.get("scale").and_then(|v| v.as_f32()) {
                cfg.output.scale = v.clamp(0.5, 4.0);
            }
            if let Some(v) = s.get("adaptive_sync").and_then(|v| v.as_bool()) {
                cfg.output.adaptive_sync = v;
            }
            cfg.output.mirror = s
                .get("mirror")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty() && *v != "none")
                .map(str::to_string);
        }

        if let Some(s) = doc.section("wm") {
            if let Some(v) = s.get("mode").and_then(|v| v.as_str()) {
                if let Some(mode) = WindowMode::parse(v) {
                    cfg.window_mode = mode;
                }
            }
        }

        // Bars.
        let mut bars: Vec<BarSpec> = Vec::new();
        for section in &doc.sections {
            if let Some(id) = section.name.strip_prefix("bar.") {
                // `[bar.X.widget.Y]` sections are widget properties, not bars.
                if id.contains(".widget.") {
                    continue;
                }
                let mut spec = BarSpec::default();
                spec.id = id.to_string();
                apply_bar_section(&mut spec, section);
                bars.push(spec);
            }
        }
        if !bars.is_empty() {
            cfg.bars = bars;
        }
        // Per-widget sections: [bar.main.widget.clock]
        for section in &doc.sections {
            if let Some(rest) = section.name.strip_prefix("bar.") {
                if let Some((bar_id, widget_id)) = rest.split_once(".widget.") {
                    let props: Vec<(String, String)> = section
                        .keys
                        .iter()
                        .map(|(k, v)| (k.clone(), value_to_string(v)))
                        .collect();
                    cfg.widget_props
                        .retain(|(k, _)| k != &format!("{bar_id}.{widget_id}"));
                    cfg.widget_props
                        .push((format!("{bar_id}.{widget_id}"), props));
                }
            }
        }

        if let Some(s) = doc.section("keys") {
            cfg.keys = s
                .keys
                .iter()
                .map(|(chord, action)| KeyBind {
                    chord: chord.clone(),
                    action: value_to_string(action),
                })
                .collect();
        }

        // Modules: [module.clock] etc.
        let mut modules: Vec<ModuleConfig> = Vec::new();
        for section in &doc.sections {
            if let Some(kind) = section.name.strip_prefix("module.") {
                let mut m = cfg
                    .modules
                    .iter()
                    .find(|m| m.kind == kind)
                    .cloned()
                    .unwrap_or_else(|| ModuleConfig::new(kind));
                if let Some(v) = section.get("enabled").and_then(|v| v.as_bool()) {
                    m.enabled = v;
                }
                if let Some(v) = section.get("idle_unload_secs").and_then(|v| v.as_u32()) {
                    m.idle_unload_secs = v;
                }
                if let Some(v) = section.get("interval_ms").and_then(|v| v.as_u32()) {
                    m.interval_ms = v.max(50);
                }
                for (k, v) in &section.keys {
                    if matches!(k.as_str(), "enabled" | "idle_unload_secs" | "interval_ms") {
                        continue;
                    }
                    m.props.push((k.clone(), value_to_string(v)));
                }
                modules.retain(|x| x.kind != kind);
                modules.push(m);
            }
        }
        cfg.modules = modules;
        cfg.extra = residual(doc);
        cfg
    }

    pub fn to_doc(&self) -> Doc {
        let mut doc = Doc::default();
        {
            let d = &self.decor;
            let s = doc.section_mut("decor");
            s.set("mode", Value::Str(d.mode.clone()));
            s.set("side", Value::Str(d.side.clone()));
            s.set("style", Value::Str(d.style.clone()));
            s.set("compact", Value::Num(d.compact as f64));
            s.set("autohide", Value::Bool(d.autohide));
            s.set("border", Value::Num(d.border as f64));
            s.set("rounding", Value::Num(d.rounding as f64));
            s.set("dim_inactive", Value::Bool(d.dim_inactive));
            s.set("dim_strength", Value::Num(d.dim_strength as f64));
            s.set("inactive_opacity", Value::Num(d.inact_opacity as f64));
            s.set("frame_shadow", Value::Bool(d.frame_shadow));
        }
        let t = &self.theme;
        {
            let s = doc.section_mut("theme");
            s.set("seed", Value::Str(t.seed.to_hex()));
            s.set("dynamic", Value::Bool(t.dynamic));
            s.set("mode", Value::Str(t.mode.name().into()));
            s.set(
                "variant",
                Value::Str(
                    if t.expressive {
                        "expressive"
                    } else {
                        "standard"
                    }
                    .into(),
                ),
            );
            s.set("font", Value::Str(t.font.clone()));
            s.set("mono_font", Value::Str(t.mono_font.clone()));
            s.set("animations", Value::Bool(t.animations));
            s.set("radius", Value::Num(t.radius as f64));
            s.set("smoothing", Value::Num(t.smoothing as f64));
            s.set("ui_scale", Value::Num(t.ui_scale as f64));
            s.set("vividness", Value::Num(t.vividness as f64));
            s.set("float_gap", Value::Num(t.float_gap as f64));
            s.set("sharp", Value::Bool(t.sharp));
            s.set("tablet_mode", Value::Bool(t.tablet_mode));
            s.set("osd_percent", Value::Bool(t.osd_percent));
            s.set("icon_weight", Value::Str(t.icon_weight.name().into()));
            s.set("music_wave", Value::Bool(t.music_wave));
            s.set("gamepad", Value::Bool(t.gamepad));
            s.set("pad_speed", Value::Num(t.pad_speed as f64));
            s.set("pad_menu", Value::Bool(t.pad_menu));
            s.set("pad_pause", Value::Bool(t.pad_pause));
        }
        {
            let g = &self.glass;
            let s = doc.section_mut("glass");
            s.set("blur_radius", Value::Num(g.blur_radius as f64));
            s.set("blur_passes", Value::Num(g.blur_passes as f64));
            s.set("refraction", Value::Num(g.refraction as f64));
            s.set("dispersion", Value::Num(g.dispersion as f64));
            s.set("thickness", Value::Num(g.thickness as f64));
            s.set("border", Value::Num(g.border as f64));
            s.set(
                "tint",
                Value::Str(format!(
                    "#{:02x}{:02x}{:02x}",
                    g.tint[0], g.tint[1], g.tint[2]
                )),
            );
            s.set("tint_strength", Value::Num(g.tint_strength as f64));
            s.set("opacity", Value::Num(g.opacity as f64));
            s.set("saturation", Value::Num(g.saturation as f64));
            s.set("brightness", Value::Num(g.brightness as f64));
            s.set("contrast", Value::Num(g.contrast as f64));
            s.set("noise", Value::Num(g.noise as f64));
            s.set("edge_softness", Value::Num(g.edge_softness as f64));
            s.set("squircle", Value::Num(g.squircle as f64));
            s.set("gpu_backdrop", Value::Bool(g.gpu_backdrop));
        }
        {
            let w = &self.wallpaper;
            let s = doc.section_mut("wallpaper");
            s.set("effect", Value::Str(w.effect.name().into()));
            s.set("tint", Value::Str(w.tint.to_hex()));
            s.set("speed", Value::Num(w.speed as f64));
            s.set("intensity", Value::Num(w.intensity as f64));
            s.set("scale", Value::Num(w.scale as f64));
            s.set("pointer_ripples", Value::Bool(w.pointer_ripples));
            s.set("image", Value::Str(self.wallpaper_image.clone()));
        }
        {
            let s = doc.section_mut("animations");
            s.set("window_style", Value::Str(self.window_style.name().into()));
            s.set("motion_blur", Value::Num(self.motion_blur as f64));
        }
        {
            let o = &self.output;
            let s = doc.section_mut("output");
            s.set("rotation", Value::Str(o.rotation.name().into()));
            s.set("auto_rotate", Value::Bool(o.auto_rotate));
            s.set("hysteresis_deg", Value::Num(o.hysteresis_deg as f64));
            s.set("scale", Value::Num(o.scale as f64));
            s.set("adaptive_sync", Value::Bool(o.adaptive_sync));
            s.set(
                "mirror",
                Value::Str(o.mirror.clone().unwrap_or_else(|| "none".into())),
            );
        }
        {
            let s = doc.section_mut("wm");
            s.set("mode", Value::Str(self.window_mode.name().into()));
        }
        for bar in &self.bars {
            write_bar(&mut doc, bar);
        }
        for (bar_id, widget_id, props) in self.widget_props_iter() {
            let mut s = Section {
                name: format!("bar.{bar_id}.widget.{widget_id}"),
                keys: Vec::new(),
            };
            for (k, v) in props {
                s.keys.push((k.clone(), Value::Str(v.clone())));
            }
            doc.sections.push(s);
        }
        if !self.keys.is_empty() {
            let s = doc.section_mut("keys");
            for kb in &self.keys {
                s.set(&kb.chord, Value::Str(kb.action.clone()));
            }
        }
        for m in &self.modules {
            let s = doc.section_mut(&format!("module.{}", m.kind));
            s.set("enabled", Value::Bool(m.enabled));
            s.set("idle_unload_secs", Value::Num(m.idle_unload_secs as f64));
            s.set("interval_ms", Value::Num(m.interval_ms as f64));
            for (k, v) in &m.props {
                if s.get(k).is_none() {
                    s.set(k, Value::Str(v.clone()));
                }
            }
        }
        // Preserve unknown keys, merging them into sections we already wrote so
        // the file never contains the same section twice.
        for section in &self.extra.sections {
            if let Some(target) = doc.sections.iter_mut().find(|s| s.name == section.name) {
                for (k, v) in &section.keys {
                    if target.get(k).is_none() {
                        target.keys.push((k.clone(), v.clone()));
                    }
                }
            } else if !section.name.is_empty() && !section.keys.is_empty() {
                doc.sections.push(section.clone());
            }
        }
        doc
    }

    fn widget_props_iter(&self) -> impl Iterator<Item = (&str, &str, &Vec<(String, String)>)> {
        self.widget_props.iter().filter_map(|(key, props)| {
            let (bar, widget) = key.split_once('.')?;
            Some((bar, widget, props))
        })
    }

    /// Attach per-widget properties from `[bar.X.widget.Y]` sections.
    pub fn apply_widget_props(&mut self) {
        for bar in &mut self.bars {
            for spec in bar
                .start
                .widgets
                .iter_mut()
                .chain(bar.center.widgets.iter_mut())
                .chain(bar.end.widgets.iter_mut())
            {
                let key = format!("{}.{}", bar.id, spec.id);
                if let Some((_, props)) = self.widget_props.iter().find(|(k, _)| k == &key) {
                    for (k, v) in props {
                        spec.set(k, v);
                    }
                }
            }
        }
    }

    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Io(e.to_string()))?;
        let doc = Doc::parse(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let mut cfg = Config::from_doc(&doc);
        cfg.apply_widget_props();
        Ok(cfg)
    }

    /// Write atomically; a crash mid-write can never truncate the user's config.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        let text = self.to_doc().to_string();
        let tmp = path.with_extension("conf.tmp");
        std::fs::write(&tmp, text).map_err(|e| ConfigError::Io(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| ConfigError::Io(e.to_string()))?;
        Ok(())
    }

    pub fn module(&self, kind: &str) -> ModuleConfig {
        self.modules
            .iter()
            .find(|m| m.kind == kind)
            .cloned()
            .unwrap_or_else(|| ModuleConfig::new(kind))
    }

    pub fn bar(&self, id: &str) -> Option<&BarSpec> {
        self.bars.iter().find(|b| b.id == id)
    }

    pub fn bar_mut(&mut self, id: &str) -> Option<&mut BarSpec> {
        self.bars.iter_mut().find(|b| b.id == id)
    }

    /// Apply a built-in layout preset. Presets replace every bar, so the
    /// result is deterministic; widget properties in `[bar.X.widget.Y]` are
    /// kept and re-applied by the caller.
    pub fn apply_preset(&mut self, name: &str) -> bool {
        let mk = |id: &str, role: Role, edge: Edge, thickness: f32| {
            let mut b = BarSpec::default();
            b.id = id.to_string();
            b.role = role;
            b.edge = edge;
            b.thickness = thickness;
            b
        };
        let zone = |align: Align, kinds: &[&str]| {
            Zone::new(align, kinds.iter().map(|k| WidgetSpec::new(k)).collect())
        };
        match name {
            // Default: macOS/Android-like floating top bar plus a dock.
            "leafy" | "default" | "macos" => {
                let mut bar = mk("main", Role::Bar, Edge::Top, 38.0);
                bar.floating = true;
                bar.margin = crate::layout::Edges::symmetric(5.0, 5.0);
                bar.length = Length::Full;
                bar.start = zone(Align::Start, &["workspaces"]);
                bar.center = zone(Align::Center, &["clock"]);
                // No launcher and no power chip on the bar: Start lives in
                // the dock, power in the start menu header.
                bar.end = zone(
                    Align::End,
                    &["visualizer", "music", "notifications", "tray", "volume", "network", "battery"],
                );
                let mut dock = mk("dock", Role::Dock, Edge::Bottom, 62.0);
                dock.length = Length::Fit;
                dock.floating = true;
                dock.autohide = false;
                dock.autohide_overlap = true;
                dock.reserve_space = false;
                dock.margin = crate::layout::Edges::symmetric(5.0, 8.0);
                dock.padding = crate::layout::Edges::symmetric(8.0, 8.0);
                dock.gap = 8.0;
                let mut dw = WidgetSpec::new("dock");
                dw.set("pinned", "firefox,org.kde.dolphin,foot,kitty,alacritty,wezterm,gnome-terminal,org.gnome.Nautilus,pcmanfm,thunar");
                dock.center = zone(Align::Center, &["dock"]);
                dock.center.widgets = vec![dw];
                self.bars = vec![bar, dock];
                self.window_mode = WindowMode::Floating;
            }
            // GNOME-like: one edge bar, no dock, no floating.
            "gnome" => {
                let mut bar = mk("main", Role::Bar, Edge::Top, 34.0);
                bar.floating = false;
                bar.reserve_space = true;
                bar.margin = crate::layout::Edges::default();
                bar.start = zone(Align::Start, &["workspaces"]);
                bar.center = zone(Align::Center, &["clock"]);
                bar.end = zone(Align::End, &["tray", "battery", "power"]);
                self.bars = vec![bar];
                self.window_mode = WindowMode::Tiling;
            }
            // Windows/KDE-like: one bottom taskbar with tasks and tray.
            "taskbar" | "windows" => {
                let mut bar = mk("main", Role::Taskbar, Edge::Bottom, 54.0);
                bar.floating = false;
                bar.reserve_space = true;
                bar.margin = crate::layout::Edges::default();
                bar.gap = 6.0;
                bar.start = zone(Align::Start, &["launcher", "workspaces", "tasks"]);
                bar.end = zone(
                    Align::End,
                    &["visualizer", "music", "tray", "battery", "power"],
                );
                self.bars = vec![bar];
                self.window_mode = WindowMode::Tiling;
            }
            // Tiny fit-content bar for minimal setups.
            "minimal" => {
                let mut bar = mk("main", Role::Bar, Edge::Top, 36.0);
                bar.floating = true;
                bar.length = Length::Fit;
                bar.align = Align::Center;
                bar.start = zone(Align::Start, &["launcher"]);
                bar.center = zone(Align::Center, &["clock"]);
                bar.end = zone(Align::End, &["battery"]);
                self.bars = vec![bar];
                self.window_mode = WindowMode::Floating;
            }
            _ => return false,
        }
        self.apply_widget_props();
        true
    }

    /// Bars assigned to a monitor, in stable order. A bar with no `monitor`
    /// applies to every output.
    pub fn bars_for<'a>(&'a self, monitor: &'a str) -> impl Iterator<Item = &'a BarSpec> + 'a {
        self.bars
            .iter()
            .filter(move |b| b.monitor.as_deref().map_or(true, |m| m == monitor))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    Io(String),
    Parse(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "io: {e}"),
            ConfigError::Parse(e) => write!(f, "parse: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

const THEME_KEYS: &[&str] = &[
    "seed",
    "dynamic",
    "mode",
    "variant",
    "expressive",
    "font",
    "mono_font",
    "animations",
    "radius",
    "corner_radius",
    "smoothing",
    "corner_smoothing",
    "ui_scale",
    "vividness",
    "float_gap",
    "sharp",
    "tablet_mode",
    "osd_percent",
    "icon_weight",
    "music_wave",
    "gamepad",
    "pad_speed",
    "pad_menu",
    "pad_pause",
];

const GLASS_KEYS: &[&str] = &[
    "blur_radius",
    "blur_passes",
    "refraction",
    "dispersion",
    "thickness",
    "tint",
    "tint_strength",
    "opacity",
    "saturation",
    "brightness",
    "contrast",
    "noise",
    "edge_softness",
    "squircle",
    "border",
    "gpu_backdrop",
];

const DECOR_KEYS: &[&str] = &["mode","side","style","compact","autohide","border","rounding","dim_inactive","dim_strength","inactive_opacity","frame_shadow"];
const WM_KEYS: &[&str] = &["mode"];
const WALLPAPER_KEYS: &[&str] = &[
    "effect",
    "image",
    "tint",
    "speed",
    "intensity",
    "scale",
    "pointer_ripples",
];
const ANIMATION_KEYS: &[&str] = &["window_style", "motion_blur"];
const OUTPUT_KEYS: &[&str] = &[
    "rotation",
    "auto_rotate",
    "hysteresis_deg",
    "scale",
    "adaptive_sync",
    "mirror",
];

const BAR_KEYS: &[&str] = &[
    "role",
    "monitor",
    "edge",
    "depth",
    "thickness",
    "length",
    "align",
    "offset",
    "gap",
    "margin",
    "padding",
    "reserve_space",
    "floating",
    "autohide",
    "autohide_delay_ms",
    "autohide_overlap",
    "autohide_timeout_ms",
    "reverse",
    "glass",
    "background",
    "radius",
    "bar_bg",
    "item_bg",
    "accent_border",
    "border_px",
    "start",
    "center",
    "end",
];

/// Keys this version understood; everything else is kept for newer versions.
fn residual(doc: &Doc) -> Doc {
    let mut out = Doc::default();
    for sec in &doc.sections {
        let filter: Option<&[&str]> = if sec.name == "theme" {
            Some(THEME_KEYS)
        } else if sec.name == "glass" {
            Some(GLASS_KEYS)
        } else if sec.name == "decor" {
            Some(DECOR_KEYS)
        } else if sec.name == "wm" {
            Some(WM_KEYS)
        } else if sec.name == "wallpaper" {
            Some(WALLPAPER_KEYS)
        } else if sec.name == "animations" {
            Some(ANIMATION_KEYS)
        } else if sec.name == "output" {
            Some(OUTPUT_KEYS)
        } else if sec.name.starts_with("bar.") && !sec.name.contains(".widget.") {
            Some(BAR_KEYS)
        } else {
            None
        };
        let keys: Vec<(String, Value)> = match filter {
            Some(known) => sec
                .keys
                .iter()
                .filter(|(k, _)| !known.contains(&k.as_str()))
                .cloned()
                .collect(),
            None => {
                // Fully consumed namespaces: `[keys]`, widget props (stored in
                // `widget_props`) and module props (stored in `ModuleConfig`).
                if sec.name.starts_with("module.") || sec.name.contains(".widget.") {
                    Vec::new()
                } else if sec.name == "keys" {
                    Vec::new()
                } else {
                    sec.keys.clone()
                }
            }
        };
        if !keys.is_empty() {
            out.sections.push(Section {
                name: sec.name.clone(),
                keys,
            });
        }
    }
    out
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::Str(s) | Value::Raw(s) => s.clone(),
        Value::Num(n) => {
            if n.fract() == 0.0 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        Value::Bool(b) => b.to_string(),
        Value::List(l) => l.join(", "),
    }
}

fn apply_bar_section(spec: &mut BarSpec, s: &Section) {
    if let Some(v) = s.get("role").and_then(|v| v.as_str()).and_then(Role::parse) {
        spec.role = v;
    }
    if let Some(v) = s.get("monitor").and_then(|v| v.as_str()) {
        spec.monitor = if v.is_empty() || v == "*" {
            None
        } else {
            Some(v.to_string())
        };
    }
    if let Some(v) = s
        .get("edge")
        .and_then(|v| v.as_str())
        .and_then(Edge::from_name)
    {
        spec.edge = v;
    }
    if let Some(v) = s.get("depth").and_then(|v| v.as_f32()) {
        spec.thickness = v.clamp(16.0, 200.0);
    }
    if let Some(v) = s.get("thickness").and_then(|v| v.as_f32()) {
        spec.thickness = v.clamp(16.0, 200.0);
    }
    if let Some(v) = s
        .get("length")
        .and_then(|v| v.as_str())
        .and_then(Length::parse)
    {
        spec.length = v;
    }
    if let Some(v) = s
        .get("align")
        .and_then(|v| v.as_str())
        .and_then(Align::parse)
    {
        spec.align = v;
    }
    if let Some(v) = s.get("offset").and_then(|v| v.as_f32()) {
        spec.offset = v;
    }
    if let Some(v) = s.get("gap").and_then(|v| v.as_f32()) {
        spec.gap = v.clamp(0.0, 64.0);
    }
    if let Some(v) = s.get("margin") {
        if let Some(e) = parse_edges(v) {
            spec.margin = e;
        }
    }
    if let Some(v) = s.get("padding") {
        if let Some(e) = parse_edges(v) {
            spec.padding = e;
        }
    }
    if let Some(v) = s.get("reserve_space").and_then(|v| v.as_bool()) {
        spec.reserve_space = v;
    }
    if let Some(v) = s.get("floating").and_then(|v| v.as_bool()) {
        spec.floating = v;
    }
    if let Some(v) = s.get("autohide").and_then(|v| v.as_bool()) {
        spec.autohide = v;
    }
    if let Some(v) = s.get("autohide_delay_ms").and_then(|v| v.as_u32()) {
        spec.autohide_delay_ms = v;
    }
    if let Some(v) = s.get("autohide_overlap").and_then(|v| v.as_bool()) {
        spec.autohide_overlap = v;
    }
    if let Some(v) = s.get("autohide_timeout_ms").and_then(|v| v.as_u32()) {
        spec.autohide_timeout_ms = v;
    }
    if let Some(v) = s.get("reverse").and_then(|v| v.as_bool()) {
        spec.reverse = v;
    }
    if let Some(v) = s.get("glass").and_then(|v| v.as_str()) {
        spec.glass = v.to_string();
    }
    if let Some(v) = s.get("background").and_then(|v| v.as_str()) {
        spec.background = v.to_string();
    }
    if let Some(v) = s.get("radius").and_then(|v| v.as_f32()) {
        spec.radius = Some(v);
    }
    if let Some(v) = s.get("bar_bg").and_then(|v| v.as_bool()) {
        spec.bar_bg = v;
    }
    if let Some(v) = s.get("item_bg").and_then(|v| v.as_bool()) {
        spec.item_bg = v;
    }
    if let Some(v) = s.get("accent_border").and_then(|v| v.as_bool()) {
        spec.accent_border = v;
    }
    if let Some(v) = s.get("border_px").and_then(|v| v.as_f32()) {
        spec.border_px = v.clamp(0.5, 8.0);
    }
    if let Some(v) = s.get("start") {
        spec.start = parse_zone(v, Align::Start);
    }
    if let Some(v) = s.get("center") {
        spec.center = parse_zone(v, Align::Center);
    }
    if let Some(v) = s.get("end") {
        spec.end = parse_zone(v, Align::End);
    }
    // Dock pin list lives on the dock widget (`pinned = a,b,c`).
    if let Some(v) = s.get("pinned").and_then(|v| v.as_str()) {
        for zone in [&mut spec.start, &mut spec.center, &mut spec.end] {
            for w in &mut zone.widgets {
                if w.kind == "dock" {
                    w.set("pinned", v);
                }
            }
        }
    }
}

/// Parse a compact widget description (`kind`, `kind@id`, `kind@id:size`).
/// Public so the shell can implement `bar <id> add <zone> <widget>`.
pub fn widget_from_str(entry: &str) -> WidgetSpec {
    parse_widget(entry, Align::Start)
}

fn parse_edges(v: &Value) -> Option<crate::layout::Edges> {
    let items = v.as_list();
    let num = |i: usize| -> Option<f32> { items.get(i)?.trim().parse().ok() };
    Some(crate::layout::Edges::new(
        num(0)?,
        num(1)?,
        num(2)?,
        num(3)?,
    ))
}

fn parse_zone(v: &Value, align: Align) -> Zone {
    let entries: Vec<String> = match v {
        Value::List(l) => l.clone(),
        other => other.as_list(),
    };
    let widgets = entries.iter().map(|e| parse_widget(e, align)).collect();
    Zone::new(align, widgets)
}

/// Widget syntax: `kind`, `kind@id`, `kind@id:size`, `kind:size`.
/// `size` is `intrinsic`, `weight`, `weight:2`, or a pixel number.
fn parse_widget(entry: &str, _align: Align) -> WidgetSpec {
    let (head, size) = match entry.rsplit_once(':') {
        Some((h, s)) if Size::parse(s).is_some() => (h, Some(s)),
        _ => (entry, None),
    };
    let (kind, id) = match head.split_once('@') {
        Some((k, i)) => (k.trim(), i.trim()),
        None => (head.trim(), head.trim()),
    };
    let mut w = WidgetSpec::new(kind);
    if !id.is_empty() {
        w.id = id.to_string();
    }
    if let Some(s) = size.and_then(Size::parse) {
        w.size = s;
    }
    w
}

fn write_bar(doc: &mut Doc, bar: &BarSpec) {
    let mut s = Section {
        name: format!("bar.{}", bar.id),
        keys: Vec::new(),
    };
    s.set("role", Value::Str(bar.role.name().into()));
    if let Some(m) = &bar.monitor {
        s.set("monitor", Value::Str(m.clone()));
    }
    s.set("edge", Value::Str(bar.edge.name().into()));
    s.set("depth", Value::Num(bar.thickness as f64));
    s.set(
        "length",
        Value::Str(match bar.length {
            Length::Full => "full".into(),
            Length::Fit => "fit".into(),
            Length::Fixed(v) => v.to_string(),
        }),
    );
    s.set("align", Value::Str(bar.align.name().into()));
    if bar.offset != 0.0 {
        s.set("offset", Value::Num(bar.offset as f64));
    }
    s.set("gap", Value::Num(bar.gap as f64));
    s.set(
        "margin",
        Value::List(vec![
            bar.margin.top.to_string(),
            bar.margin.right.to_string(),
            bar.margin.bottom.to_string(),
            bar.margin.left.to_string(),
        ]),
    );
    s.set(
        "padding",
        Value::List(vec![
            bar.padding.top.to_string(),
            bar.padding.right.to_string(),
            bar.padding.bottom.to_string(),
            bar.padding.left.to_string(),
        ]),
    );
    s.set("reserve_space", Value::Bool(bar.reserve_space));
    s.set("floating", Value::Bool(bar.floating));
    s.set("autohide", Value::Bool(bar.autohide));
    if bar.autohide {
        s.set(
            "autohide_delay_ms",
            Value::Num(bar.autohide_delay_ms as f64),
        );
        s.set("autohide_overlap", Value::Bool(bar.autohide_overlap));
        s.set(
            "autohide_timeout_ms",
            Value::Num(bar.autohide_timeout_ms as f64),
        );
    }
    if bar.reverse {
        s.set("reverse", Value::Bool(true));
    }
    s.set("glass", Value::Str(bar.glass.clone()));
    if !bar.background.is_empty() {
        s.set("background", Value::Str(bar.background.clone()));
    }
    if let Some(r) = bar.radius {
        s.set("radius", Value::Num(r as f64));
    }
    s.set("bar_bg", Value::Bool(bar.bar_bg));
    s.set("item_bg", Value::Bool(bar.item_bg));
    s.set("accent_border", Value::Bool(bar.accent_border));
    s.set("border_px", Value::Num(bar.border_px as f64));
    s.set("start", Value::List(zone_to_list(&bar.start)));
    s.set("center", Value::List(zone_to_list(&bar.center)));
    s.set("end", Value::List(zone_to_list(&bar.end)));
    if let Some(pinned) = bar.widgets().find(|w| w.kind == "dock").and_then(|w| w.get("pinned")) {
        s.set("pinned", Value::Str(pinned.to_string()));
    }
    doc.sections.push(s);
}

fn zone_to_list(zone: &Zone) -> Vec<String> {
    zone.widgets
        .iter()
        .map(|w| {
            let mut out = w.kind.clone();
            if w.id != w.kind {
                out.push('@');
                out.push_str(&w.id);
            }
            match w.size {
                Size::Intrinsic => {}
                Size::Fixed(v) => {
                    out.push(':');
                    out.push_str(&v.to_string());
                }
                Size::Weight(v) => {
                    out.push_str(":weight");
                    if (v - 1.0).abs() > f32::EPSILON {
                        out.push(':');
                        out.push_str(&v.to_string());
                    }
                }
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_image_parses_and_saves() {
        let doc = Doc::parse("[wallpaper]\nimage = \"/tmp/wall.png\"\n").unwrap();
        let cfg = Config::from_doc(&doc);
        assert_eq!(cfg.wallpaper_image, "/tmp/wall.png");
        let path = std::env::temp_dir().join(format!(
            "leafy-config-{}-{}.conf",
            std::process::id(),
            "wallpaper"
        ));
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // `format_value` only quotes when needed, so re-parse instead of
        // matching the exact spelling.
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.wallpaper_image, "/tmp/wall.png");
    }

    #[test]
    fn parses_sections_and_values() {
        let doc = Doc::parse(
            r##"
            # leading comment
            [theme]
            seed = "#ff8800"
            animations = true
            ui_scale = 1.25
            font = "Noto Sans"

            [bar.main]
            edge = left
            start = launcher, workspaces@ws:weight
            end = [clock, battery]
        "##,
        )
        .unwrap();
        let theme = doc.section("theme").unwrap();
        assert_eq!(theme.get("seed").unwrap().as_str(), Some("#ff8800"));
        assert_eq!(theme.get("animations").unwrap().as_bool(), Some(true));
        assert_eq!(theme.get("ui_scale").unwrap().as_f32(), Some(1.25));
        let bar = doc.section("bar.main").unwrap();
        assert_eq!(bar.get("edge").unwrap().as_str(), Some("left"));
        assert_eq!(
            bar.get("start").unwrap().as_list(),
            vec!["launcher", "workspaces@ws:weight"]
        );
        assert_eq!(bar.get("end").unwrap().as_list(), vec!["clock", "battery"]);
    }

    #[test]
    fn comments_inside_quotes_are_preserved() {
        let doc = Doc::parse("[x]\nk = \"a # b\"").unwrap();
        assert_eq!(
            doc.section("x").unwrap().get("k").unwrap().as_str(),
            Some("a # b")
        );
    }

    #[test]
    fn parse_errors_report_line() {
        let err = Doc::parse("[ok]\nbroken line").unwrap_err();
        assert_eq!(err.line, 2);
    }

    #[test]
    fn widget_syntax() {
        assert_eq!(parse_widget("clock", Align::Start).kind, "clock");
        assert_eq!(parse_widget("clock", Align::Start).id, "clock");
        let w = parse_widget("media@m1:weight", Align::Start);
        assert_eq!(w.kind, "media");
        assert_eq!(w.id, "m1");
        assert_eq!(w.size, Size::Weight(1.0));
        let w = parse_widget("clock:80", Align::Start);
        assert_eq!(w.size, Size::Fixed(80.0));
    }

    #[test]
    fn round_trip_default_config() {
        let cfg = Config::default();
        let doc = cfg.to_doc();
        let text = doc.to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.theme, cfg.theme);
        assert_eq!(back.glass, cfg.glass);
        assert_eq!(back.bars, cfg.bars);
        assert_eq!(back.keys, cfg.keys);
        assert_eq!(back.modules.len(), cfg.modules.len());
        assert_eq!(back.to_doc().to_string(), text);
    }

    #[test]
    fn unknown_keys_survive() {
        let text = "[theme]\nseed = \"#101010\"\nfuture_thing = 42\n\n[unknown]\nfoo = bar\n";
        let cfg = Config::from_doc(&Doc::parse(text).unwrap());
        let out = cfg.to_doc().to_string();
        assert!(out.contains("future_thing = 42"), "{out}");
        assert!(out.contains("[unknown]"), "{out}");
        assert!(out.contains("foo = bar"), "{out}");
    }

    #[test]
    fn glass_values_are_clamped_on_load() {
        let cfg =
            Config::from_doc(&Doc::parse("[glass]\nblur_radius = 4000\nopacity = 2\n").unwrap());
        assert_eq!(cfg.glass.blur_radius, crate::glass::MAX_BLUR_RADIUS);
        assert_eq!(cfg.glass.opacity, 1.0);
    }

    #[test]
    fn full_bar_layout_loads() {
        let text = r#"
            [bar.main]
            role = taskbar
            edge = bottom
            depth = 56
            start = workspaces
            center = dock
            end = clock, tray
            [bar.main.widget.clock]
            format = "%H:%M"
        "#;
        let mut cfg = Config::from_doc(&Doc::parse(text).unwrap());
        cfg.apply_widget_props();
        let bar = cfg.bar("main").unwrap();
        assert_eq!(bar.role, Role::Taskbar);
        assert_eq!(bar.edge, Edge::Bottom);
        assert_eq!(bar.thickness, 56.0);
        let clock = bar
            .widgets()
            .find(|w| w.kind == "clock")
            .expect("clock widget");
        assert_eq!(clock.get("format"), Some("%H:%M"));
    }

    #[test]
    fn save_and_load_file() {
        let dir = std::env::temp_dir().join(format!("leafy-cfg-{}", std::process::id()));
        let path = dir.join("leafy.conf");
        let mut cfg = Config::default();
        cfg.theme.seed = Color::rgb(10, 200, 120);
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.theme.seed, cfg.theme.seed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bars_for_monitor_filters() {
        let mut cfg = Config::default();
        cfg.bars[0].monitor = Some("DP-1".into());
        assert_eq!(cfg.bars_for("DP-1").count(), 2);
        assert_eq!(cfg.bars_for("HDMI-A-1").count(), 1);
    }
}
