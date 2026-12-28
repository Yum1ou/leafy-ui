//! Configuration: one human-editable file, parsed without dependencies.
//!
//! Syntax is deliberately boring (INI-like, TOML-flavoured values):
//!
//! ```ini
//! [theme]
//! seed = "#7c9cff"
//! mode = dark
//! scheme = expressive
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

    /// The value as text whatever it parsed as: `90` is "90".
    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::Str(s) | Value::Raw(s) => Some(s.clone()),
            Value::Num(n) if n.fract() == 0.0 => Some(format!("{}", *n as i64)),
            Value::Num(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            Value::List(_) => None,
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

pub(crate) fn parse_value(raw: &str) -> Value {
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
    // A bare `90` or `true` reads back as a number or a bool, not as the
    // text that was saved (`rotation = 90` was lost on every restart).
    let reads_as_other = s.parse::<f64>().is_ok() || matches!(s, "true" | "false");
    if !s.is_empty()
        && !reads_as_other
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.:/%+@".contains(c))
    {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

pub(crate) fn format_value(v: &Value) -> String {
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
    pub fn parse(s: &str) -> Option<Self> {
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

pub const WIDGET_BGS: &[(&str, &str)] = &[("glass", "Glass (blurred)"), ("icons", "Like app icons"), ("solid", "Solid")];

/// Colours of the palette for app icons and their backgrounds; "" is the
/// background's usual one.
pub const ICON_COLORS: &[(&str, &str)] = &[
    ("", "Automatic"),
    ("accent", "Accent"),
    ("secondary", "Second colour"),
    ("tertiary", "Third colour"),
    ("container", "Light accent"),
    ("container2", "Light second colour"),
    ("container3", "Light third colour"),
    ("text", "Text colour"),
    ("surface", "Background colour"),
    ("panel", "Panel colour"),
    ("panel2", "Light panel colour"),
    ("outline", "Outline colour"),
    ("inverse", "Opposite colour"),
];
/// Glitter's dock: 28 of 46.
pub const ICON_FILL: f32 = 0.61;

/// Glitter's app icon colouring (`recolor_icons.py`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconTint {
    /// The icons' own colours.
    #[default]
    Off,
    /// Own colours with 30 % of the accent (Glitter's default, set in
    /// `Theme::default` of the config).
    Tint,
    /// Shades of the accent by the original's brightness.
    Mono,
    /// Saturated colours turn into the accent, white into the dark tone.
    Remap,
    /// A sign of one colour; a picture gets shades of it.
    One,
}

impl IconTint {
    pub const ALL: [IconTint; 5] = [IconTint::One, IconTint::Off, IconTint::Tint, IconTint::Mono, IconTint::Remap];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "off" | "none" => Some(IconTint::Off),
            "tint" => Some(IconTint::Tint),
            "mono" => Some(IconTint::Mono),
            "remap" => Some(IconTint::Remap),
            "one" => Some(IconTint::One),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            IconTint::Off => "off",
            IconTint::Tint => "tint",
            IconTint::Mono => "mono",
            IconTint::Remap => "remap",
            IconTint::One => "one",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IconTint::Off => "Original colours",
            IconTint::Tint => "Tinted",
            IconTint::Mono => "Monochrome",
            IconTint::Remap => "Accent colours",
            IconTint::One => "One colour",
        }
    }
}

/// What sits behind an app icon (the shell draws it; Glitter's packs are
/// bare signs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconPlate {
    /// A round tinted plate (Glitter's dock).
    #[default]
    Solid,
    /// See-through, blurred glass.
    Glass,
    /// The icon alone.
    None,
}

impl IconPlate {
    pub const ALL: [IconPlate; 3] = [IconPlate::Solid, IconPlate::Glass, IconPlate::None];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "solid" => Some(IconPlate::Solid),
            "glass" => Some(IconPlate::Glass),
            "none" | "off" => Some(IconPlate::None),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            IconPlate::Solid => "solid",
            IconPlate::Glass => "glass",
            IconPlate::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IconPlate::Solid => "Solid",
            IconPlate::Glass => "Glass (blurred)",
            IconPlate::None => "None",
        }
    }
}

/// The Glitter icon pack app icons come from by default.
pub const DEFAULT_ICON_PACK: &str = "custom:Glitter Wypełnione";

/// What stands by the clock while notifications wait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotifMark {
    /// Glitter's dot before the time.
    #[default]
    Dot,
    /// Android's small icons of the apps, after the time.
    Icons,
    Off,
}

impl NotifMark {
    pub const ALL: [NotifMark; 3] = [NotifMark::Dot, NotifMark::Icons, NotifMark::Off];

    pub fn parse(s: &str) -> Option<Self> {
        NotifMark::ALL.into_iter().find(|m| m.name() == s)
    }

    pub fn name(self) -> &'static str {
        ["dot", "icons", "off"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Dot", "App icons", "Hidden"][self as usize]
    }
}

/// How the battery shows in the bars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatteryStyle {
    /// Android 16/17: the percent inside the icon.
    #[default]
    Inside,
    /// The icon alone.
    Icon,
    /// The percent alone.
    Percent,
    /// The percent beside the icon.
    Beside,
}

impl BatteryStyle {
    pub const ALL: [BatteryStyle; 4] = [BatteryStyle::Inside, BatteryStyle::Icon, BatteryStyle::Percent, BatteryStyle::Beside];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "inside" => Some(BatteryStyle::Inside),
            "icon" => Some(BatteryStyle::Icon),
            "percent" => Some(BatteryStyle::Percent),
            "beside" => Some(BatteryStyle::Beside),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BatteryStyle::Inside => "inside",
            BatteryStyle::Icon => "icon",
            BatteryStyle::Percent => "percent",
            BatteryStyle::Beside => "beside",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BatteryStyle::Inside => "Percent inside",
            BatteryStyle::Icon => "Icon only",
            BatteryStyle::Percent => "Percent only",
            BatteryStyle::Beside => "Percent beside",
        }
    }

    pub fn icon(self) -> bool {
        self != BatteryStyle::Percent
    }

    /// The number as text next to (or instead of) the icon.
    pub fn text(self) -> bool {
        matches!(self, BatteryStyle::Percent | BatteryStyle::Beside)
    }
}

/// Where the tablet drawer keeps its search field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrawerSearch {
    #[default]
    Top,
    /// By the thumbs (One UI, Android 16's option).
    Bottom,
    /// None drawn; typing on a keyboard still searches.
    Hidden,
}

impl DrawerSearch {
    pub const ALL: [DrawerSearch; 3] = [DrawerSearch::Top, DrawerSearch::Bottom, DrawerSearch::Hidden];

    pub fn id(self) -> &'static str {
        ["top", "bottom", "hidden"][self as usize]
    }

    pub fn from_id(id: &str) -> Option<DrawerSearch> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }
}

/// How the icons of the tablet's home screen or drawer are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLook {
    /// Icon size, 1 = Android's.
    pub icon: f32,
    /// Columns and rows, 0 = as many as fit well.
    pub cols: u8,
    pub rows: u8,
    pub labels: bool,
    /// The dock under it.
    pub dock: f32,
}

impl Default for GridLook {
    fn default() -> Self {
        Self { icon: 1.0, cols: 0, rows: 0, labels: true, dock: 1.0 }
    }
}

/// How tablet mode's app drawer groups the apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrawerStyle {
    /// Android: one A–Z grid.
    #[default]
    List,
    /// iOS App Library / Nothing: a tile per category.
    Categories,
    /// A list under letters.
    Letters,
    /// Categories that unfold.
    Groups,
    /// Pages of icons to arrange, with folders.
    Pages,
}

/// The start menu of a desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartStyle {
    /// Glitter: a card per category over the whole screen.
    #[default]
    Cards,
    /// Windows 10: a list under letters, pinned tiles beside it.
    Letters,
    /// The same with categories that unfold.
    Groups,
    /// macOS: pages of icons to arrange, with folders.
    Pages,
}

impl StartStyle {
    pub const ALL: [StartStyle; 4] = [StartStyle::Cards, StartStyle::Letters, StartStyle::Groups, StartStyle::Pages];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "cards" | "categories" | "glitter" => Some(StartStyle::Cards),
            "letters" | "windows" => Some(StartStyle::Letters),
            "groups" => Some(StartStyle::Groups),
            "pages" | "launchpad" | "macos" => Some(StartStyle::Pages),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            StartStyle::Cards => "cards",
            StartStyle::Letters => "letters",
            StartStyle::Groups => "groups",
            StartStyle::Pages => "pages",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StartStyle::Cards => "Categories",
            StartStyle::Letters => "List with letters",
            StartStyle::Groups => "Expandable categories",
            StartStyle::Pages => "Pages and folders",
        }
    }
}

impl DrawerStyle {
    pub const ALL: [DrawerStyle; 5] = [DrawerStyle::List, DrawerStyle::Categories, DrawerStyle::Letters, DrawerStyle::Groups, DrawerStyle::Pages];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "list" | "android" | "az" => Some(DrawerStyle::List),
            "categories" | "ios" | "nothing" | "library" => Some(DrawerStyle::Categories),
            "letters" | "windows" => Some(DrawerStyle::Letters),
            "groups" => Some(DrawerStyle::Groups),
            "pages" | "launchpad" | "macos" => Some(DrawerStyle::Pages),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DrawerStyle::List => "list",
            DrawerStyle::Categories => "categories",
            DrawerStyle::Letters => "letters",
            DrawerStyle::Groups => "groups",
            DrawerStyle::Pages => "pages",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DrawerStyle::List => "A–Z list",
            DrawerStyle::Categories => "Categories",
            DrawerStyle::Letters => "List with letters",
            DrawerStyle::Groups => "Expandable categories",
            DrawerStyle::Pages => "Pages and folders",
        }
    }
}

/// How tablet mode's recents (overview) lays out the apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecentsStyle {
    /// Android 17 on a tablet: the last app big, older ones in two rows.
    #[default]
    Android,
    /// iOS / iPadOS: a fanned deck of overlapping cards.
    Ios,
    /// MIUI / HyperOS: a vertical grid with a round clear button.
    Miui,
}

impl RecentsStyle {
    pub const ALL: [RecentsStyle; 3] = [RecentsStyle::Android, RecentsStyle::Ios, RecentsStyle::Miui];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "android" | "aosp" | "pixel" => Some(RecentsStyle::Android),
            "ios" | "ipados" | "apple" | "deck" => Some(RecentsStyle::Ios),
            "miui" | "hyperos" | "xiaomi" | "grid" => Some(RecentsStyle::Miui),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            RecentsStyle::Android => "android",
            RecentsStyle::Ios => "ios",
            RecentsStyle::Miui => "miui",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RecentsStyle::Android => "Android",
            RecentsStyle::Ios => "iOS",
            RecentsStyle::Miui => "MIUI / HyperOS",
        }
    }
}

/// Which icon family draws the shell's flat icons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconStyle {
    /// Phosphor (the default set).
    #[default]
    Phosphor,
    /// Google Material Symbols Rounded, with the Android 16/17 battery and
    /// Wi-Fi in the bar.
    Material,
}

impl IconStyle {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "phosphor" => Some(IconStyle::Phosphor),
            "material" | "material3" | "m3" => Some(IconStyle::Material),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            IconStyle::Phosphor => "phosphor",
            IconStyle::Material => "material",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IconStyle::Phosphor => "Phosphor",
            IconStyle::Material => "Material",
        }
    }
}

/// Phosphor icon weight for the shell's flat icons.
/// How a window goes to the dock (and comes back).
/// `[wallpaper]`: what moves over the picture and how it follows.
#[derive(Clone, Debug, PartialEq)]
pub struct WallConfig {
    /// Up to three effects at once, drawn in this order (`wallfx::EFFECTS`).
    pub fx: [String; 3],
    /// Effects and looks follow the music while it plays.
    pub music: bool,
    /// Another way to draw the picture (`wallfx::LOOKS`), or empty.
    pub look: String,
    /// The picture gives way a little under the pointer.
    pub parallax: bool,
    /// It swells with the beat.
    pub pulse: bool,
    /// Effects also while running from the battery.
    pub on_battery: bool,
    /// Each theme keeps its own wallpaper.
    pub per_theme: bool,
    /// `theme=/path`, one per theme.
    pub themed: Vec<(String, String)>,
    /// Pictures taken off the list of wallpapers (never deleted).
    pub hidden: Vec<String>,
}

impl Default for WallConfig {
    fn default() -> Self {
        WallConfig {
            fx: Default::default(),
            music: true,
            look: String::new(),
            parallax: false,
            pulse: false,
            on_battery: false,
            per_theme: true,
            themed: Vec::new(),
            hidden: Vec::new(),
        }
    }
}

impl WallConfig {
    /// Remember (or bring back) the picture of theme `key`.
    pub fn remember(&mut self, key: &str, path: &str) {
        self.themed.retain(|(k, _)| k != key);
        if !path.is_empty() {
            self.themed.push((key.to_string(), path.to_string()));
        }
    }

    pub fn of_theme(&self, key: &str) -> Option<&str> {
        self.themed.iter().find(|(k, _)| k == key).map(|(_, p)| p.as_str())
    }

    fn read(&mut self, get: impl Fn(&str) -> Option<Value>) {
        let text = |k: &str| get(k).and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        let on = |k: &str, to: &mut bool| {
            if let Some(v) = get(k).and_then(|v| v.as_bool()) {
                *to = v;
            }
        };
        if let Some(v) = text("fx") {
            let mut names = v.split('+').map(str::trim).map(|n| if crate::wallfx::known(n) { n.to_string() } else { String::new() });
            self.fx = std::array::from_fn(|_| names.next().unwrap_or_default());
        }
        if let Some(v) = text("look") {
            self.look = crate::wallfx::look(&v).unwrap_or("").to_string();
        }
        on("parallax", &mut self.parallax);
        on("pulse", &mut self.pulse);
        on("fx_music", &mut self.music);
        on("fx_on_battery", &mut self.on_battery);
        on("per_theme", &mut self.per_theme);
        if let Some(v) = text("themed") {
            self.themed = v.split('|').filter_map(|p| p.split_once('=')).map(|(k, p)| (k.trim().to_string(), p.trim().to_string())).collect();
        }
        if let Some(v) = text("hidden") {
            self.hidden = v.split('|').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
        }
    }

    fn write(&self, mut set: impl FnMut(&str, Value)) {
        set("fx", Value::Str(self.fx.join("+")));
        set("look", Value::Str(self.look.clone()));
        set("parallax", Value::Bool(self.parallax));
        set("pulse", Value::Bool(self.pulse));
        set("fx_music", Value::Bool(self.music));
        set("fx_on_battery", Value::Bool(self.on_battery));
        set("per_theme", Value::Bool(self.per_theme));
        set("themed", Value::Str(self.themed.iter().map(|(k, p)| format!("{k}={p}")).collect::<Vec<_>>().join("|")));
        set("hidden", Value::Str(self.hidden.join("|")));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinimizeEffect {
    /// Android 17's shrink into the icon with a little of macOS's genie:
    /// the bottom leads, so the window flows in as a soft trapezoid.
    Hybrid,
    /// Poured into its dock icon (macOS's genie).
    Genie,
    /// Shrinks into the icon (Android).
    Scale,
    /// Sinks a little toward the dock and fades (Windows, GNOME).
    Fade,
    /// Just disappears.
    Off,
}

impl MinimizeEffect {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Genie => "genie",
            Self::Scale => "scale",
            Self::Fade => "fade",
            Self::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hybrid" => Some(Self::Hybrid),
            "genie" | "magic" | "macos" => Some(Self::Genie),
            "scale" | "android" => Some(Self::Scale),
            "fade" => Some(Self::Fade),
            "off" | "none" => Some(Self::Off),
            _ => None,
        }
    }
}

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
    /// A named theme (`palettes`): empty = colours from the accent.
    pub palette: String,
    /// Used by day while `mode` is automatic; empty = the same one.
    pub palette_day: String,
    /// The flag in the leaf (`pride`), empty: none; one was seen already.
    pub pride: String,
    pub pride_seen: bool,
    /// Which of the theme's seven accents.
    pub palette_accent: u8,
    /// The user's themes, `Name #base #text #accent`.
    pub own_palettes: Vec<String>,
    /// Which of the wallpaper's (up to four) accents to follow.
    pub accent_index: u8,
    pub mode: ModeSetting,
    /// How the palette is made from the seed.
    pub scheme: Variant,
    /// Background chroma and lightness, 0..2 of the scheme's own.
    pub bg_saturation: f32,
    pub bg_lightness: f32,
    /// Black backgrounds in dark mode.
    pub amoled: bool,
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
    /// Accent chroma, 0..2 of the scheme's own.
    pub vividness: f32,
    /// Glitter `Theme.floatGap` (SPEC §2): gap between floating surfaces and
    /// the screen edge. Persisted so a user can widen it in settings.
    pub float_gap: f32,
    /// Glitter `Theme.sharp`: collapses every `Theme.r(v)` to 0 and hides
    /// the black screen corners.
    pub sharp: bool,
    /// Glitter `Theme.tabletMode`: Android-like gesture bar + recents.
    pub tablet_mode: bool,
    /// Interface language: `auto` (system locale), `en` or `pl`.
    pub language: String,
    /// Glitter `Theme.notifLines`: body lines a notification wraps to
    /// (0 = no limit).
    pub notif_lines: u32,
    /// Glitter `Theme.notifMax`: newest notifications the clock popup lists.
    pub notif_max: u32,
    /// The dot or the apps' icons by the clock, and how many of those.
    pub notif_mark: NotifMark,
    pub notif_icons: u32,
    /// Do not disturb: notifications go to the list, without a card or sound.
    pub dnd: bool,
    /// Apps whose notifications are dropped (Settings → Notifications).
    pub notif_blocked: Vec<String>,
    /// Apps out of the lists, and names of the user's own: `(id, name)`.
    pub apps_hidden: Vec<(String, String)>,
    pub app_names: Vec<(String, String)>,
    /// Show the value (`62%`) next to the OSD slider, not above it.
    /// Off = bare slider, like Android Quick Settings tiles.
    pub osd_percent: bool,
    /// Phosphor icon weight (`.ttf` glyphs) for the bar and the dock.
    pub icon_weight: IconWeight,
    pub icon_style: IconStyle,
    /// App icons: `custom:<pack>` (Glitter's folders of icons),
    /// `theme:<icon theme>`, or empty for the system theme.
    pub icon_pack: String,
    /// App icon colouring.
    pub icon_tint: IconTint,
    /// Colours of app icons and of what is under them (`ICON_COLORS`).
    pub icon_color: String,
    pub plate_color: String,
    /// How much of its background an icon takes.
    pub icon_fill: f32,
    /// App icon background.
    pub icon_plate: IconPlate,
    /// Tablet mode's app drawer: A–Z list or category tiles.
    pub drawer_style: DrawerStyle,
    pub start_style: StartStyle,
    /// Pinned tiles beside the start menu's lists.
    pub start_tiles: bool,
    /// Battery in the bars: percent inside, icon, percent, or both.
    pub battery_style: BatteryStyle,
    /// Tablet mode: show the gesture handle (the swipes work either way).
    pub gesture_handle: bool,
    /// The handle's width and height and the strip it lives in, dp.
    pub handle_width: f32,
    pub handle_height: f32,
    pub nav_height: f32,
    /// Their colours (`ICON_COLORS`; empty: by themselves).
    pub handle_color: String,
    pub nav_color: String,
    /// Tablet home screen: app names under the icons.
    pub home_labels: bool,
    /// Size of tablet mode's dock.
    pub home_dock: f32,
    /// Tablet launcher: icon size and grid (0 = automatic) of the home
    /// screen and of the drawer.
    pub home_icon: f32,
    pub home_cols: u8,
    pub home_rows: u8,
    /// Icons and widgets stay where they are.
    pub home_locked: bool,
    pub drawer_icon: f32,
    pub drawer_cols: u8,
    pub drawer_labels: bool,
    /// Density of the drawer's background, 1 = the usual.
    pub drawer_fill: f32,
    pub drawer_search: DrawerSearch,
    /// Tablet: two taps on the empty home screen turn the screen off.
    pub tap_sleep: bool,
    /// Tablet: the control centre on its own (pulled on the right), the
    /// notifications on theirs (on the left); off: one sheet with both.
    pub split_shade: bool,
    /// The Desktop folder's files on the wallpaper (not in tablet mode).
    pub desktop_icons: bool,
    /// Their names with the endings (`.txt`).
    pub desktop_endings: bool,
    /// The icon pack and the plate of app icons, on the desktop too.
    pub desktop_pack: bool,
    /// How large its icons are (1: 56 px).
    pub desktop_size: f32,
    /// What is under widgets (`WIDGET_BGS`).
    pub widget_bg: String,
    /// Tablet recents: `android`, `ios` or `miui`.
    pub recents_style: RecentsStyle,
    /// Glitter `Theme.musicWave`: the Now Playing progress is the animated
    /// WaveSlide instead of the compact Slide.
    pub music_wave: bool,
    /// How things move, the user's own curve and the speed of it all.
    pub motion: crate::spring::Motion,
    pub motion_curve: [f32; crate::spring::BANDS],
    pub motion_speed: f32,
    /// The gamepad moves the pointer (Glitter `Theme.gamepad`).
    pub gamepad: bool,
    /// How fast (Glitter `Theme.padSpeed`).
    pub pad_speed: f32,
    /// The Guide button opens the console screen (Glitter `Theme.padMenu`).
    pub pad_menu: bool,
    /// The game stops while that screen is open (Glitter `Theme.padPause`).
    pub pad_pause: bool,
    /// The console it looks like: a name from `console::LAYOUTS`.
    pub pad_layout: String,
    /// Games for emulators; empty: the usual folders (`library.rs`).
    pub rom_dir: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            seed: Color::rgb(203, 166, 247),
            dynamic: true,
            mode: ModeSetting::Dark,
            palette: String::new(),
            palette_day: String::new(),
            pride: String::new(),
            pride_seen: false,
            palette_accent: 0,
            own_palettes: Vec::new(),
            accent_index: 0,
            scheme: Variant::Expressive,
            bg_saturation: 1.0,
            bg_lightness: 1.0,
            amoled: false,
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
            language: "auto".to_string(),
            notif_lines: 4,
            notif_max: 8,
            notif_mark: NotifMark::Dot,
            notif_icons: 4,
            dnd: false,
            notif_blocked: Vec::new(),
            apps_hidden: Vec::new(),
            app_names: Vec::new(),
            osd_percent: true,
            icon_weight: IconWeight::Fill,
            icon_style: IconStyle::Material,
            icon_pack: DEFAULT_ICON_PACK.to_string(),
            icon_tint: IconTint::One,
            icon_color: "accent".into(),
            plate_color: "container".into(),
            icon_fill: ICON_FILL,
            icon_plate: IconPlate::Solid,
            drawer_style: DrawerStyle::List,
            start_style: StartStyle::Cards,
            start_tiles: false,
            battery_style: BatteryStyle::Inside,
            gesture_handle: true,
            handle_width: 220.0,
            handle_height: 4.0,
            nav_height: 32.0,
            handle_color: String::new(),
            nav_color: String::new(),
            home_labels: true,
            home_dock: 1.0,
            home_icon: 1.0,
            home_cols: 0,
            home_rows: 0,
            home_locked: false,
            drawer_icon: 1.0,
            drawer_cols: 0,
            drawer_labels: true,
            drawer_fill: 1.0,
            drawer_search: DrawerSearch::Top,
            tap_sleep: true,
            split_shade: false,
            desktop_icons: false,
            desktop_endings: false,
            desktop_pack: true,
            desktop_size: 1.0,
            widget_bg: "glass".into(),
            recents_style: RecentsStyle::Android,
            music_wave: true,
            motion: Default::default(),
            motion_curve: crate::spring::CURVE,
            motion_speed: 1.0,
            gamepad: false,
            pad_speed: 0.5,
            pad_menu: true,
            pad_pause: true,
            pad_layout: "xmb".into(),
            rom_dir: String::new(),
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
        self.scheme
    }

    pub fn tweaks(&self) -> crate::color::Tweaks {
        crate::color::Tweaks { accent: self.vividness, background: self.bg_saturation, lightness: self.bg_lightness, amoled: self.amoled }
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
    /// Title bars in the tiling and scrolling layouts.
    pub tiled_bars: bool,
    pub border: f32,    // clamped 0..24
    /// A second border in the accent colour, round the first (0: none).
    pub accent_border: f32,
    /// On the other windows too, paler.
    pub accent_all: bool,
    pub rounding: f32,  // clamped 0..60
    pub dim_inactive: bool,
    pub dim_strength: f32, // 0..0.8
    pub inact_opacity: f32, // 0.4..1
    pub frame_shadow: bool,
    /// The compositor draws the window frame and a blurred backdrop under
    /// every window (Glitter: Hyprland blur behind windows), with the same
    /// glass sliders as the panels.
    pub window_blur: bool,
    /// Their glass shows the windows and icons beneath, not the wallpaper alone.
    pub see_windows: bool,
    /// How many times a second moving things are blurred again at most (0:
    /// every frame).
    pub glass_fps: u32,
}

impl Default for DecorConfig {
    fn default() -> Self {
        Self {
            mode: "quickshell".into(),
            side: "left".into(),
            style: "dots".into(),
            compact: 0,
            autohide: true,
            tiled_bars: true,
            // As wide as in Windows 7 and 8.
            border: 8.0,
            accent_border: 0.0,
            accent_all: false,
            // The dock's and panels' 28 px, so windows match them.
            rounding: 28.0,
            dim_inactive: false,
            dim_strength: 0.25,
            inact_opacity: 1.0,
            frame_shadow: false,
            window_blur: true,
            see_windows: false,
            glass_fps: 0,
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
        self.accent_border = if self.accent_border.is_finite() { self.accent_border.clamp(0.0, 8.0) } else { 0.0 };
        self.rounding = self.rounding.round().clamp(0.0, 60.0);
        if !self.rounding.is_finite() { self.rounding = 28.0; }
        self.dim_strength = if self.dim_strength.is_finite() { self.dim_strength.clamp(0.0, 0.8) } else { 0.25 };
        self.inact_opacity = if self.inact_opacity.is_finite() { self.inact_opacity.clamp(0.4, 1.0) } else { 1.0 };
        self
    }
    pub fn bar_h(&self) -> f32 { 34.0 }
    pub fn bar_c(&self) -> f32 { 16.0 }
    pub fn live(&self) -> bool { self.mode == "quickshell" }
}

/// Mouse, touchpad and keyboard, as Glitter's Input page (Hyprland
/// `input {}`): applied to every libinput device and the seat's keyboard.
/// System sounds, as Glitter's `Sfx`: one master switch, their own volume
/// (not the system's) and events switched off one by one.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundsConfig {
    pub enabled: bool,
    /// 0..1, passed to `pw-play --volume`.
    pub volume: f32,
    /// Event ids (`sounds::CATALOG`) that stay silent.
    pub off: Vec<String>,
    /// An XDG sound theme (`/usr/share/sounds/NAME`), `leafy` for the
    /// built-in synthesised set, or `auto`: Ocean, else freedesktop, else
    /// the built-in one.
    pub theme: String,
    /// Where Music plays: a sound card's name (`hw:CARD=PCH,DEV=0`), past the
    /// system's mixer, or empty for the system's output.
    pub music_device: String,
}

impl Default for SoundsConfig {
    fn default() -> Self {
        Self { enabled: true, volume: 0.7, off: Vec::new(), theme: "auto".into(), music_device: String::new() }
    }
}

impl SoundsConfig {
    fn read(s: &Section) -> Self {
        let mut c = Self::default();
        if let Some(v) = s.get("enabled").and_then(|v| v.as_bool()) {
            c.enabled = v;
        }
        if let Some(v) = s.get("volume").and_then(|v| v.as_f32()) {
            c.volume = v.clamp(0.0, 1.0);
        }
        c.off = split_list(s.get("off").and_then(|v| v.as_str()).unwrap_or(""));
        if let Some(v) = s.get("theme").and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()) {
            // A theme name is a folder name: nothing that walks elsewhere.
            if !v.contains('/') && !v.starts_with('.') {
                c.theme = v.to_string();
            }
        }
        c.music_device = s.get("music_device").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        c
    }

    fn write(&self, s: &mut Section) {
        s.set("enabled", Value::Bool(self.enabled));
        s.set("volume", Value::Num(self.volume as f64));
        s.set("off", Value::Str(self.off.join(",")));
        s.set("theme", Value::Str(self.theme.clone()));
        s.set("music_device", Value::Str(self.music_device.clone()));
    }

    /// Event `id` plays.
    pub fn plays(&self, id: &str) -> bool {
        self.enabled && !self.off.iter().any(|o| o == id)
    }
}

/// `[access]`, as Glitter's `Access`: a colour filter over the whole screen,
/// the magnifier and the pointer moved with keys.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessConfig {
    /// One of [`FILTERS`].
    pub filter: String,
    /// 1..6 times.
    pub zoom: f32,
    pub mouse_keys: bool,
}

/// Colour filters: id, name.
pub const FILTERS: [(&str, &str); 7] = [
    ("none", "None"),
    ("invert", "Inverted colours"),
    ("gray", "Greyscale"),
    ("contrast", "High contrast"),
    ("protan", "Red-blind (protanopia)"),
    ("deutan", "Green-blind (deuteranopia)"),
    ("tritan", "Blue-blind (tritanopia)"),
];

impl Default for AccessConfig {
    fn default() -> Self {
        Self { filter: "none".into(), zoom: 1.0, mouse_keys: false }
    }
}

impl AccessConfig {
    fn read(s: &Section) -> Self {
        let d = Self::default();
        let filter = s.get("filter").and_then(|v| v.as_str()).map(str::trim).filter(|v| FILTERS.iter().any(|f| f.0 == *v));
        Self {
            filter: filter.map_or(d.filter, str::to_string),
            zoom: s.get("zoom").and_then(|v| v.as_f32()).unwrap_or(1.0).clamp(1.0, 6.0),
            mouse_keys: s.get("mouse_keys").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }

    fn write(&self, s: &mut Section) {
        s.set("filter", Value::Str(self.filter.clone()));
        s.set("zoom", Value::Num(self.zoom as f64));
        s.set("mouse_keys", Value::Bool(self.mouse_keys));
    }
}

/// `[lock]`: what the lock screen shows besides the password.
#[derive(Clone, Debug, PartialEq)]
pub struct LockConfig {
    /// The hours over the minutes, large.
    pub tall_clock: bool,
    /// The player: off, small, medium or large.
    pub media: String,
    pub battery: bool,
    pub date: bool,
    /// How many notifications wait: off, count, apps (never what they say).
    pub notifs: String,
    /// Lock when the screen turns off by itself.
    pub on_blank: bool,
    /// Asked to sleep while something plays: lock and turn the screen off,
    /// and sleep when it ends.
    pub play_on: bool,
}

pub const LOCK_MEDIA: [(&str, &str); 4] = [("off", "Off"), ("small", "Small"), ("medium", "Medium"), ("large", "Large")];
pub const LOCK_NOTIFS: [(&str, &str); 3] = [("off", "Off"), ("count", "How many"), ("apps", "How many and from which apps")];

impl Default for LockConfig {
    fn default() -> Self {
        Self { tall_clock: false, media: "medium".into(), battery: false, date: false, notifs: "count".into(), on_blank: true, play_on: true }
    }
}

impl LockConfig {
    pub const KEYS: &'static [&'static str] = &["tall_clock", "media", "battery", "date", "notifs", "on_blank", "play_on"];

    fn read(s: &Section) -> Self {
        let d = Self::default();
        let on = |k: &str, d: bool| s.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let of = |k: &str, list: &[(&str, &str)], d: String| s.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| list.iter().any(|x| x.0 == *v)).map_or(d, str::to_string);
        Self {
            tall_clock: on("tall_clock", d.tall_clock),
            media: of("media", &LOCK_MEDIA, d.media),
            battery: on("battery", d.battery),
            date: on("date", d.date),
            notifs: of("notifs", &LOCK_NOTIFS, d.notifs),
            on_blank: on("on_blank", d.on_blank),
            play_on: on("play_on", d.play_on),
        }
    }

    fn write(&self, s: &mut Section) {
        for (k, v) in [("tall_clock", self.tall_clock), ("battery", self.battery), ("date", self.date), ("on_blank", self.on_blank), ("play_on", self.play_on)] {
            s.set(k, Value::Bool(v));
        }
        s.set("media", Value::Str(self.media.clone()));
        s.set("notifs", Value::Str(self.notifs.clone()));
    }
}

pub use crate::automation::Rule;

/// `[auto]`: Glitter's automations, and the apps of the last session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutoConfig {
    pub rules: Vec<Rule>,
    /// Open the apps that were open when the last session ended.
    pub restore: bool,
}

impl AutoConfig {
    fn read(s: &Section) -> Self {
        let rules = s.keys.iter().filter(|(k, _)| k.starts_with("rule")).filter_map(|(_, v)| Rule::parse(&v.as_text()?)).collect();
        Self { rules, restore: s.get("restore").and_then(|v| v.as_bool()).unwrap_or(false) }
    }

    fn write(&self, s: &mut Section) {
        s.keys.retain(|(k, _)| !k.starts_with("rule"));
        s.set("restore", Value::Bool(self.restore));
        for (i, r) in self.rules.iter().enumerate() {
            s.set(&format!("rule{}", i + 1), Value::Str(r.to_string()));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InputConfig {
    /// Content follows the fingers (touchpads).
    pub natural_scroll: bool,
    /// A wheel notch reaches other apps spread over a few frames.
    pub smooth_wheel: bool,
    /// Content stretches a little past its end and springs back (Leafy's
    /// windows, and browsers of the Firefox family).
    pub bounce: bool,
    pub tap_to_click: bool,
    /// The touchpad ignores the palm while typing.
    pub disable_while_typing: bool,
    /// Primary and secondary buttons swapped.
    pub left_handed: bool,
    /// Pointer acceleration (libinput adaptive) or a flat 1:1 pointer.
    pub accel: bool,
    /// libinput pointer speed, -1..1.
    pub pointer_speed: f32,
    /// Touchpad scroll distance multiplier, 0.2..3.
    pub scroll_speed: f32,
    /// Key repeat: delay before it starts (ms) and keys per second.
    pub repeat_delay: u32,
    pub repeat_rate: u32,
    /// xkb layout(s), comma separated ("pl,us"); empty = the system's.
    pub kb_layout: String,
    pub kb_variant: String,
    /// xkb options, e.g. `grp:alt_shift_toggle` (switch layouts).
    pub kb_options: String,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            natural_scroll: false,
            smooth_wheel: true,
            bounce: false,
            tap_to_click: true,
            disable_while_typing: true,
            left_handed: false,
            accel: true,
            pointer_speed: 0.0,
            scroll_speed: 1.0,
            repeat_delay: 350,
            repeat_rate: 35,
            kb_layout: String::new(),
            kb_variant: String::new(),
            kb_options: String::new(),
        }
    }
}

impl InputConfig {
    fn read(s: &Section) -> Self {
        let mut c = Self::default();
        let b = |k: &str, v: &mut bool| {
            if let Some(x) = s.get(k).and_then(|v| v.as_bool()) {
                *v = x;
            }
        };
        b("natural_scroll", &mut c.natural_scroll);
        b("smooth_wheel", &mut c.smooth_wheel);
        b("bounce", &mut c.bounce);
        b("tap_to_click", &mut c.tap_to_click);
        b("disable_while_typing", &mut c.disable_while_typing);
        b("left_handed", &mut c.left_handed);
        b("accel", &mut c.accel);
        if let Some(v) = s.get("pointer_speed").and_then(|v| v.as_f32()) {
            c.pointer_speed = v.clamp(-1.0, 1.0);
        }
        if let Some(v) = s.get("scroll_speed").and_then(|v| v.as_f32()) {
            c.scroll_speed = v.clamp(0.2, 3.0);
        }
        if let Some(v) = s.get("repeat_delay").and_then(|v| v.as_f32()) {
            c.repeat_delay = (v.round() as u32).clamp(150, 1000);
        }
        if let Some(v) = s.get("repeat_rate").and_then(|v| v.as_f32()) {
            c.repeat_rate = (v.round() as u32).clamp(5, 80);
        }
        let t = |k: &str| s.get(k).and_then(|v| v.as_str()).map(|v| v.trim().to_string()).unwrap_or_default();
        c.kb_layout = t("kb_layout");
        c.kb_variant = t("kb_variant");
        c.kb_options = t("kb_options");
        c
    }

    fn write(&self, s: &mut Section) {
        s.set("natural_scroll", Value::Bool(self.natural_scroll));
        s.set("smooth_wheel", Value::Bool(self.smooth_wheel));
        s.set("bounce", Value::Bool(self.bounce));
        s.set("tap_to_click", Value::Bool(self.tap_to_click));
        s.set("disable_while_typing", Value::Bool(self.disable_while_typing));
        s.set("left_handed", Value::Bool(self.left_handed));
        s.set("accel", Value::Bool(self.accel));
        s.set("pointer_speed", Value::Num(self.pointer_speed as f64));
        s.set("scroll_speed", Value::Num(self.scroll_speed as f64));
        s.set("repeat_delay", Value::Num(self.repeat_delay as f64));
        s.set("repeat_rate", Value::Num(self.repeat_rate as f64));
        s.set("kb_layout", Value::Str(self.kb_layout.clone()));
        s.set("kb_variant", Value::Str(self.kb_variant.clone()));
        s.set("kb_options", Value::Str(self.kb_options.clone()));
    }

    /// The keyboard part differs (layout or repeat must be re-applied).
    pub fn keyboard_differs(&self, other: &Self) -> bool {
        self.kb_layout != other.kb_layout
            || self.kb_variant != other.kb_variant
            || self.kb_options != other.kb_options
            || self.repeat_delay != other.repeat_delay
            || self.repeat_rate != other.repeat_rate
    }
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

/// Nothing is pinned to a new dock: it shows the open apps.
pub const DEFAULT_DOCK_PINS: &str = "";

/// What used to be pinned by itself, and so was written into every config:
/// read as "nothing". (Each pin lists alternatives separated by `|`; the
/// dock shows the first installed.)
const FORMER_DOCK_PINS: &str = "firefox|zen|librewolf|chromium|google-chrome|brave-browser|org.mozilla.firefox,\
org.kde.dolphin|org.gnome.Nautilus|thunar|pcmanfm|nemo|pcmanfm-qt,\
foot|kitty|Alacritty|com.mitchellh.ghostty|org.wezfurlong.wezterm|org.kde.konsole|org.gnome.Console|org.gnome.Terminal|xfce4-terminal";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Settings of Leafy's own apps (`appset`), only what was changed.
    pub apps: std::collections::BTreeMap<String, String>,
    /// Browsers (`leafy-browser`), only what was changed.
    pub browser: std::collections::BTreeMap<String, String>,
    /// Addons that are on (`addons`), each with the values it put aside.
    pub addons: std::collections::BTreeMap<String, String>,
    /// "Ultra Leafy" is on (`ultra`): the values it put aside.
    pub ultra: Option<String>,
    pub decor: DecorConfig,
    /// Mouse, touchpad and keyboard (`[input]`, Glitter's Input page).
    pub input: InputConfig,
    pub sounds: SoundsConfig,
    pub saver: crate::saver::SaverConfig,
    pub fx: crate::fx::FxConfig,
    pub theme: ThemeConfig,
    pub glass: Glass,
    pub wallpaper: Wallpaper,
    /// Wallpaper image path ("" = procedural field / autodiscover). Kept
    /// outside `Wallpaper` so that struct stays `Copy`.
    pub wallpaper_image: String,
    pub wall: WallConfig,
    pub window_mode: WindowMode,
    /// `[wm] xwayland`: run Xwayland so X11-only apps (games, Steam, older
    /// tools) open. Off by default: it costs memory even when unused.
    pub xwayland: bool,
    /// `[wm] gap`: between tiled windows and around them, logical px.
    pub window_gap: f32,
    /// `[wm] workspaces`: how many desktops.
    pub workspaces: u8,
    /// `[wm] focus_follows`: the window under the pointer is focused.
    pub focus_follows: bool,
    /// `[wm] hot_corner`, `_tr`, `_bl`, `_br`: what the screen's corners do
    /// (none|start|search|cc|wallpapers|desktop|lock|cmd), upper left first.
    pub hot_corners: [String; 4],
    /// `[wm] search_edge`: left | right | top | bottom | off, where the
    /// search's handle waits; `search_at`: auto | top | middle | bottom,
    /// where the field opens.
    pub search_edge: String,
    pub search_at: String,
    /// `[wm] hot_command`: what `cmd` in a corner runs.
    pub hot_command: String,
    /// `[wm] on_top, everywhere`: apps whose windows stay over the others,
    /// and on every desktop.
    pub on_top: Vec<String>,
    pub everywhere: Vec<String>,
    pub access: AccessConfig,
    pub lock: LockConfig,
    pub login: crate::login::LoginConfig,
    pub fetch: crate::fetch::FetchConfig,
    /// Ask GitHub for a newer LeafyUI, once after the start.
    pub update_check: bool,
    pub auto: AutoConfig,
    pub window_style: WindowStyle,
    /// 0 disables trail ghosts, 1 is the strongest. Only costs fill rate while
    /// an animation is actually moving.
    pub motion_blur: f32,
    /// Pointer: use the system XCursor theme (else LeafyUI's own set, drawn
    /// like Glitter's in the theme's colours).
    pub cursor_system: bool,
    /// The arrow has a notch cut into its back.
    pub cursor_cutout: bool,
    /// The arrow has a tail (like the classic pointer).
    pub cursor_stem: bool,
    /// Pointer size in logical px (24 = the usual).
    pub cursor_size: u32,
    /// A flat PNG used as the arrow: its shape gets the theme's fill and an
    /// outline. Empty = the built-in arrow.
    pub cursor_image: String,
    /// Shake the mouse to make the pointer big for a moment (macOS, Glitter).
    pub cursor_shake: bool,
    /// How big it grows, px.
    pub cursor_shake_size: u32,
    /// Direction changes within 0.8 s that count as a shake (more = harder).
    pub cursor_shake_flips: u32,
    /// Motion blur behind the moving pointer (fading copies).
    pub cursor_tail: bool,
    /// The arrow's outline light instead of the accent (Glitter).
    pub cursor_light: bool,
    /// Its strength.
    pub cursor_blur: f32,
    /// Dragged windows wobble a little, like jelly (0 = off).
    pub window_jelly: f32,
    /// A window let go while moving fast slides on a little (0 = off).
    pub window_glide: f32,
    /// How a window goes to the dock.
    pub minimize_effect: MinimizeEffect,
    pub output: OutputSettings,
    pub bars: Vec<BarSpec>,
    pub modules: Vec<ModuleConfig>,
    /// Per-widget property overrides, keyed by `bar_id.widget_id`.
    pub widget_props: Vec<(String, Vec<(String, String)>)>,
    /// The pinned apps while a layout without a dock is on (not saved).
    pub dock_pins: Option<String>,
    pub keys: Vec<KeyBind>,
    /// `[remap]`: keys and mouse buttons that act as others.
    pub remap: Vec<crate::keys::Remap>,
    /// Anything not understood, preserved for round-tripping.
    pub extra: Doc,
}

/// See `Config::desk_look`.
#[derive(Clone, Debug, PartialEq)]
pub struct DeskLook {
    bars: Vec<BarSpec>,
    widget_props: Vec<(String, Vec<(String, String)>)>,
    decor: DecorConfig,
    theme: ThemeConfig,
    window_gap: f32,
    search_edge: String,
    minimize_effect: MinimizeEffect,
    window_style: WindowStyle,
}

/// Built-in bar layouts the editor offers: name, label.
pub const LAYOUTS: &[(&str, &str)] = &[
    ("leafy", "Leafy"),
    ("windows11", "Windows 11"),
    ("windows", "Windows 10"),
    ("macos", "macOS"),
    ("ubuntu", "Ubuntu"),
    ("caelestia", "Caelestia"),
    ("kde", "KDE Plasma"),
    ("gnome", "GNOME"),
];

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
            // Buttons of maximized / snapped windows, then the workspaces.
            vec![WidgetSpec::new("winctl"), WidgetSpec::new("workspaces")],
        );
        // Glitter: the song (cover, title, strokes) right beside the clock.
        bar.center = Zone::new(Align::Center, vec![WidgetSpec::new("clock"), WidgetSpec::new("timer"), WidgetSpec::new("music")]);
        bar.end = Zone::new(
            Align::End,
            vec![
                // Only there while recording / Caps Lock is on / something
                // was copied.
                WidgetSpec::new("rec"),
                WidgetSpec::new("caps"),
                WidgetSpec::new("clips"),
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
        dock_widget.set("pinned", DEFAULT_DOCK_PINS);
        dock.center = Zone::new(Align::Center, vec![dock_widget]);

        Self {
            apps: Default::default(),
            browser: Default::default(),
            addons: Default::default(),
            ultra: None,
            decor: DecorConfig::default(),
            input: InputConfig::default(),
            sounds: SoundsConfig::default(),
            saver: Default::default(),
            fx: crate::fx::FxConfig::default(),
            theme: ThemeConfig::default(),
            glass: Glass::default(),
            wallpaper: Wallpaper::default(),
            wallpaper_image: String::new(),
            wall: WallConfig::default(),
            window_mode: WindowMode::Floating,
            xwayland: false,
            window_gap: 8.0,
            workspaces: 3,
            focus_follows: true,
            hot_corners: std::array::from_fn(|_| "none".into()),
            search_edge: "left".into(),
            search_at: "auto".into(),
            hot_command: String::new(),
            on_top: Vec::new(),
            everywhere: Vec::new(),
            access: AccessConfig::default(),
            lock: LockConfig::default(),
            login: Default::default(),
            fetch: Default::default(),
            update_check: true,
            auto: AutoConfig::default(),
            window_style: WindowStyle::Hybrid,
            motion_blur: 0.0,
            cursor_system: false,
            cursor_cutout: false,
            cursor_stem: false,
            cursor_size: 24,
            cursor_image: String::new(),
            cursor_shake: true,
            cursor_shake_size: 64,
            cursor_shake_flips: 8,
            cursor_tail: false,
            cursor_light: false,
            cursor_blur: 0.5,
            window_jelly: 0.35,
            window_glide: 0.5,
            minimize_effect: MinimizeEffect::Hybrid,
            output: OutputSettings::default(),
            bars: vec![bar, dock],
            modules: [
                "clock", "battery", "network", "audio", "media", "tray", "power",
            ]
            .iter()
            .map(|k| ModuleConfig::new(k))
            .collect(),
            dock_pins: None,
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
                    // `terminal` = $TERMINAL or the first installed one.
                    action: "spawn:terminal".into(),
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
                KeyBind {
                    chord: "Super+Space".into(),
                    action: "search".into(),
                },
            ],
            remap: Vec::new(),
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
            if let Some(v) = s.get("tiled_bars").and_then(|v| v.as_bool()) { d.tiled_bars = v; }
            if let Some(v) = s.get("border").and_then(|v| v.as_f32()) { d.border = v; }
            if let Some(v) = s.get("accent_border").and_then(|v| v.as_f32()) { d.accent_border = v; }
            if let Some(v) = s.get("accent_all").and_then(|v| v.as_bool()) { d.accent_all = v; }
            // 18 was the written default before windows matched the dock (no
            // setting ever offered it): read it as today's default.
            if let Some(v) = s.get("rounding").and_then(|v| v.as_f32()) { d.rounding = if v == 18.0 { 28.0 } else { v }; }
            if let Some(v) = s.get("dim_inactive").and_then(|v| v.as_bool()) { d.dim_inactive = v; }
            if let Some(v) = s.get("dim_strength").and_then(|v| v.as_f32()) { d.dim_strength = v; }
            if let Some(v) = s.get("inactive_opacity").and_then(|v| v.as_f32()) { d.inact_opacity = v; }
            if let Some(v) = s.get("frame_shadow").and_then(|v| v.as_bool()) { d.frame_shadow = v; }
            if let Some(v) = s.get("window_blur").and_then(|v| v.as_bool()) { d.window_blur = v; }
            if let Some(v) = s.get("see_windows").and_then(|v| v.as_bool()) { d.see_windows = v; }
            if let Some(v) = s.get("glass_fps").and_then(|v| v.as_u32()) { d.glass_fps = v.min(240); }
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
            // (`variant` and `expressive` in older files only made the
            // colours a little stronger; they are read past.)
            if let Some(v) = s.get("scheme").and_then(|v| v.as_str()).and_then(Variant::parse) {
                t.scheme = v;
            }
            if let Some(v) = s.get("palette").and_then(|v| v.as_str()) {
                t.palette = v.trim().to_string();
            }
            if let Some(v) = s.get("pride").and_then(|v| v.as_str()) {
                t.pride = v.trim().to_string();
                t.pride_seen = true;
            }
            if let Some(v) = s.get("palette_day").and_then(|v| v.as_str()) {
                t.palette_day = v.trim().to_string();
            }
            if let Some(v) = s.get("palette_accent").and_then(|v| v.as_f32()) {
                t.palette_accent = v.clamp(0.0, 6.0) as u8;
            }
            if let Some(v) = s.get("own_palettes").and_then(|v| v.as_str()) {
                t.own_palettes = v.split(';').map(str::trim).filter(|l| crate::palettes::parse_own(l).is_some()).map(str::to_string).collect();
            }
            if let Some(v) = s.get("accent_index").and_then(|v| v.as_f32()) {
                t.accent_index = v.clamp(0.0, 3.0) as u8;
            }
            if let Some(v) = s.get("bg_saturation").and_then(|v| v.as_f32()) {
                t.bg_saturation = v.clamp(0.0, 2.0);
            }
            if let Some(v) = s.get("bg_lightness").and_then(|v| v.as_f32()) {
                t.bg_lightness = v.clamp(0.0, 2.0);
            }
            if let Some(v) = s.get("amoled").and_then(|v| v.as_bool()) {
                t.amoled = v;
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
                t.vividness = v.clamp(0.0, 2.0);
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
            if let Some(v) = s.get("notif_lines").and_then(|v| v.as_f32()) {
                t.notif_lines = v.clamp(0.0, 40.0) as u32;
            }
            if let Some(v) = s.get("dnd").and_then(|v| v.as_bool()) {
                t.dnd = v;
            }
            if let Some(m) = s.get("notif_mark").and_then(|v| v.as_str()).and_then(NotifMark::parse) {
                t.notif_mark = m;
            }
            if let Some(v) = s.get("notif_icons").and_then(|v| v.as_f32()) {
                t.notif_icons = v.clamp(1.0, 10.0) as u32;
            }
            if let Some(v) = s.get("notif_max").and_then(|v| v.as_f32()) {
                t.notif_max = v.clamp(1.0, 50.0) as u32;
            }
            for (key, to) in [("apps_hidden", &mut t.apps_hidden), ("app_names", &mut t.app_names)] {
                if let Some(v) = s.get(key).and_then(|v| v.as_str()) {
                    *to = v.split('|').filter_map(|p| p.split_once('=')).map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).filter(|p| !p.0.is_empty() && !p.1.is_empty()).collect();
                }
            }
            if let Some(v) = s.get("notif_blocked").and_then(|v| v.as_str()) {
                t.notif_blocked = v.split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect();
            }
            if let Some(v) = s.get("language").and_then(|v| v.as_str()) {
                let v = v.trim().to_ascii_lowercase();
                t.language = if crate::i18n::Lang::SETTINGS.contains(&v.as_str()) { v } else { "auto".into() };
            }
            if let Some(v) = s.get("icon_weight").and_then(|v| v.as_str()) {
                if let Some(w) = IconWeight::parse(v) {
                    t.icon_weight = w;
                }
            }
            if let Some(v) = s.get("icon_style").and_then(|v| v.as_str()) {
                if let Some(st) = IconStyle::parse(v) {
                    t.icon_style = st;
                }
            }
            if let Some(v) = s.get("gesture_handle").and_then(|v| v.as_bool()) {
                t.gesture_handle = v;
            }
            if let Some(v) = s.get("widget_bg").and_then(|v| v.as_str()).filter(|v| WIDGET_BGS.iter().any(|w| w.0 == *v)) {
                t.widget_bg = v.into();
            }
            if let Some(v) = s.get("desktop_size").and_then(|v| v.as_f32()).filter(|v| v.is_finite()) {
                t.desktop_size = v.clamp(0.5, 2.5);
            }
            if let Some(v) = s.get("desktop_pack").and_then(|v| v.as_bool()) {
                t.desktop_pack = v;
            }
            if let Some(v) = s.get("desktop_endings").and_then(|v| v.as_bool()) {
                t.desktop_endings = v;
            }
            if let Some(v) = s.get("desktop_icons").and_then(|v| v.as_bool()) {
                t.desktop_icons = v;
            }
            if let Some(v) = s.get("split_shade").and_then(|v| v.as_bool()) {
                t.split_shade = v;
            }
            if let Some(v) = s.get("tap_sleep").and_then(|v| v.as_bool()) {
                t.tap_sleep = v;
            }
            for (key, to, lo, hi) in [("home_icon", &mut t.home_icon, 0.6, 1.6), ("home_dock", &mut t.home_dock, 0.6, 1.6), ("drawer_icon", &mut t.drawer_icon, 0.6, 1.6), ("drawer_fill", &mut t.drawer_fill, 0.2, 1.0), ("handle_width", &mut t.handle_width, 40.0, 600.0), ("handle_height", &mut t.handle_height, 2.0, 16.0), ("nav_height", &mut t.nav_height, 0.0, 64.0)] {
                if let Some(v) = s.get(key).and_then(|v| v.as_f32()).filter(|v| v.is_finite()) {
                    *to = v.clamp(lo, hi);
                }
            }
            for (key, to) in [("home_cols", &mut t.home_cols), ("home_rows", &mut t.home_rows), ("drawer_cols", &mut t.drawer_cols)] {
                if let Some(v) = s.get(key).and_then(|v| v.as_f32()) {
                    *to = v.clamp(0.0, 12.0) as u8;
                }
            }
            for (key, to) in [("home_locked", &mut t.home_locked), ("drawer_labels", &mut t.drawer_labels)] {
                if let Some(v) = s.get(key).and_then(|v| v.as_bool()) {
                    *to = v;
                }
            }
            if let Some(v) = s.get("drawer_search").and_then(|v| v.as_str()).and_then(DrawerSearch::from_id) {
                t.drawer_search = v;
            }
            if let Some(v) = s.get("home_labels").and_then(|v| v.as_bool()) {
                t.home_labels = v;
            }
            if let Some(v) = s.get("icon_pack").and_then(|v| v.as_str()) {
                t.icon_pack = v.to_string();
            }
            if let Some(v) = s.get("icon_tint").and_then(|v| v.as_str()).and_then(IconTint::parse) {
                t.icon_tint = v;
            }
            let color = |key: &str| s.get(key).and_then(|v| v.as_text()).filter(|v| ICON_COLORS.iter().any(|c| c.0 == v));
            if let Some(v) = color("icon_color").filter(|v| !v.is_empty()) {
                t.icon_color = v;
            }
            for (key, to) in [("handle_color", &mut t.handle_color), ("nav_color", &mut t.nav_color)] {
                if let Some(v) = color(key) {
                    *to = v;
                }
            }
            if let Some(v) = color("plate_color") {
                t.plate_color = v;
            }
            if let Some(v) = s.get("icon_fill").and_then(|v| v.as_f32()).filter(|v| v.is_finite()) {
                t.icon_fill = v.clamp(0.4, 1.0);
            }
            if let Some(v) = s.get("icon_plate").and_then(|v| v.as_str()).and_then(IconPlate::parse) {
                t.icon_plate = v;
            }
            if let Some(st) = s.get("battery_style").and_then(|v| v.as_str()).and_then(BatteryStyle::parse) {
                t.battery_style = st;
            }
            if let Some(v) = s.get("start_tiles").and_then(|v| v.as_bool()) {
                t.start_tiles = v;
            }
            if let Some(v) = s.get("start_style").and_then(|v| v.as_str()).and_then(StartStyle::parse) {
                t.start_style = v;
            }
            if let Some(v) = s.get("drawer_style").and_then(|v| v.as_str()) {
                if let Some(st) = DrawerStyle::parse(v) {
                    t.drawer_style = st;
                }
            }
            if let Some(v) = s.get("recents_style").and_then(|v| v.as_str()) {
                if let Some(st) = RecentsStyle::parse(v) {
                    t.recents_style = st;
                }
            }
            if let Some(v) = s.get("motion").and_then(|v| v.as_str()).and_then(crate::spring::Motion::parse) {
                t.motion = v;
            }
            if let Some(v) = s.get("motion_curve").and_then(|v| v.as_text()) {
                let p: Vec<f32> = v.split_whitespace().filter_map(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).collect();
                if let Ok(p) = <[f32; crate::spring::BANDS]>::try_from(p) {
                    t.motion_curve = p.map(|v| v.clamp(crate::spring::BAND_LOW, crate::spring::BAND_HIGH));
                }
            }
            if let Some(v) = s.get("motion_speed").and_then(|v| v.as_f32()).filter(|v| v.is_finite()) {
                t.motion_speed = v.clamp(0.25, 2.0);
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
            if let Some(v) = s.get("pad_layout").and_then(|v| v.as_str()) {
                t.pad_layout = v.into();
            }
            t.rom_dir = s.get("rom_dir").and_then(|v| v.as_text()).unwrap_or_default();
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
            cfg.wall.read(|k| s.get(k).cloned());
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
            if let Some(v) = s.get("cursor_system").and_then(|v| v.as_bool()) {
                cfg.cursor_system = v;
            }
            if let Some(v) = s.get("cursor_cutout").and_then(|v| v.as_bool()) {
                cfg.cursor_cutout = v;
            }
            if let Some(v) = s.get("cursor_stem").and_then(|v| v.as_bool()) {
                cfg.cursor_stem = v;
            }
            if let Some(v) = s.get("cursor_size").and_then(|v| v.as_f32()) {
                cfg.cursor_size = (v.round() as u32).clamp(16, 64);
            }
            if let Some(v) = s.get("cursor_image").and_then(|v| v.as_str()) {
                cfg.cursor_image = v.trim().to_string();
            }
            if let Some(v) = s.get("cursor_shake").and_then(|v| v.as_bool()) {
                cfg.cursor_shake = v;
            }
            if let Some(v) = s.get("cursor_shake_size").and_then(|v| v.as_f32()) {
                cfg.cursor_shake_size = (v.round() as u32).clamp(32, 128);
            }
            if let Some(v) = s.get("cursor_shake_flips").and_then(|v| v.as_f32()) {
                cfg.cursor_shake_flips = (v.round() as u32).clamp(3, 14);
            }
            if let Some(v) = s.get("cursor_tail").and_then(|v| v.as_bool()) {
                cfg.cursor_tail = v;
            }
            if let Some(v) = s.get("cursor_light").and_then(|v| v.as_bool()) {
                cfg.cursor_light = v;
            }
            if let Some(v) = s.get("cursor_blur").and_then(|v| v.as_f32()) {
                cfg.cursor_blur = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("window_jelly").and_then(|v| v.as_f32()) {
                cfg.window_jelly = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("window_glide").and_then(|v| v.as_f32()) {
                cfg.window_glide = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("minimize_effect").and_then(|v| v.as_str()).and_then(MinimizeEffect::parse) {
                cfg.minimize_effect = v;
            }
        }

        for sec in doc.sections.iter().filter(|s| s.name.starts_with("monitor.")) {
            let name = sec.name.trim_start_matches("monitor.").to_string();
            if name.is_empty() {
                continue;
            }
            let m = crate::output::MonitorSettings {
                name,
                scale: sec.get("scale").and_then(|v| v.as_f32()).map(|v| v.clamp(0.5, 4.0)),
                rotation: sec.get("rotation").and_then(|v| v.as_text()).and_then(|v| Rotation::parse(&v)),
                mode: sec.get("mode").and_then(|v| v.as_str()).filter(|v| !v.is_empty() && *v != "auto").map(str::to_string),
                position: sec.get("position").and_then(|v| v.as_str()).and_then(|v| {
                    let (x, y) = v.split_once(',')?;
                    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
                }),
            };
            cfg.output.monitors.push(m);
        }
        if let Some(s) = doc.section("output") {
            if let Some(v) = s.get("rotation").and_then(|v| v.as_text()) {
                if let Some(rotation) = Rotation::parse(&v) {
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
            if let Some(v) = s.get("awake").and_then(|v| v.as_bool()) {
                cfg.output.awake = v;
            }
            if let Some(v) = s.get("scale_chosen").and_then(|v| v.as_bool()) {
                cfg.output.scale_chosen = v;
            }
            if let Some(v) = s.get("low_battery").and_then(|v| v.as_f32()) {
                cfg.output.low_battery = v.clamp(0.0, 50.0) as u32;
            }
            if let Some(v) = s.get("night_light").and_then(|v| v.as_bool()) {
                cfg.output.night_light = v;
            }
            if let Some(v) = s.get("night_warmth").and_then(|v| v.as_f32()) {
                cfg.output.night_warmth = v.clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("night_schedule").and_then(|v| v.as_str()) {
                cfg.output.night_schedule = crate::output::parse_schedule(v);
            }
            if let Some(v) = s.get("screen_off").and_then(|v| v.as_f32()) {
                cfg.output.screen_off_s = v.max(0.0) as u32;
            }
            cfg.output.mode = s
                .get("mode")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty() && *v != "auto")
                .map(str::to_string);
        }

        if let Some(s) = doc.section("fx") {
            cfg.fx = crate::fx::FxConfig::read(s);
        }
        if let Some(s) = doc.section("saver") {
            cfg.saver = crate::saver::SaverConfig::read(s);
        }
        if let Some(s) = doc.section("sounds") {
            cfg.sounds = SoundsConfig::read(s);
        }
        if let Some(s) = doc.section("input") {
            cfg.input = InputConfig::read(s);
        }

        if let Some(s) = doc.section("wm") {
            if let Some(v) = s.get("mode").and_then(|v| v.as_str()) {
                if let Some(mode) = WindowMode::parse(v) {
                    cfg.window_mode = mode;
                }
            }
            if let Some(v) = s.get("xwayland").and_then(|v| v.as_bool()) {
                cfg.xwayland = v;
            }
            if let Some(v) = s.get("gap").and_then(|v| v.as_f32()) {
                cfg.window_gap = v.clamp(0.0, 40.0);
            }
            if let Some(v) = s.get("workspaces").and_then(|v| v.as_f32()) {
                cfg.workspaces = v.clamp(1.0, 9.0) as u8;
            }
            if let Some(v) = s.get("focus_follows").and_then(|v| v.as_bool()) {
                cfg.focus_follows = v;
            }
            for (to, key) in [(&mut cfg.search_edge, "search_edge"), (&mut cfg.search_at, "search_at")] {
                if let Some(v) = s.get(key).and_then(|v| v.as_str()) {
                    *to = v.trim().to_string();
                }
            }
            for (corner, key) in cfg.hot_corners.iter_mut().zip(CORNER_KEYS) {
                if let Some(v) = s.get(key).and_then(|v| v.as_str()) {
                    *corner = v.trim().to_string();
                }
            }
            let apps = |key: &str| -> Vec<String> { s.get(key).and_then(|v| v.as_text()).unwrap_or_default().split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect() };
            (cfg.on_top, cfg.everywhere) = (apps("on_top"), apps("everywhere"));
            cfg.hot_command = s.get("hot_command").and_then(|v| v.as_text()).unwrap_or_default();
        }
        if let Some(v) = doc.section("wm").and_then(|s| s.get("update_check")).and_then(|v| v.as_bool()) {
            cfg.update_check = v;
        }
        if let Some(s) = doc.section("fetch") {
            cfg.fetch = crate::fetch::FetchConfig::read(s);
        }
        if let Some(s) = doc.section("access") {
            cfg.access = AccessConfig::read(s);
        }
        if let Some(s) = doc.section("lock") {
            cfg.lock = LockConfig::read(s);
        }
        if let Some(s) = doc.section("login") {
            cfg.login = crate::login::LoginConfig::read(s);
        }
        if let Some(s) = doc.section("auto") {
            cfg.auto = AutoConfig::read(s);
        }
        if let Some(s) = doc.section("apps") {
            cfg.apps = s.keys.iter().filter_map(|(k, v)| Some((k.clone(), v.as_text()?))).collect();
        }
        if let Some(s) = doc.section("browser") {
            cfg.browser = s.keys.iter().filter_map(|(k, v)| Some((k.clone(), v.as_text()?))).collect();
        }
        if let Some(s) = doc.section("addons") {
            cfg.addons = s.keys.iter().map(|(k, v)| (k.clone(), v.as_text().unwrap_or_default())).collect();
        }
        if let Some(s) = doc.section("ultra") {
            cfg.ultra = s.get("was").and_then(|v| v.as_text());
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
        // Bars from before the window buttons: they go in front of the
        // workspaces (Glitter's place for them).
        for bar in &mut bars {
            if bar.widgets().any(|w| w.kind == "winctl") {
                continue;
            }
            if let Some(i) = bar.start.widgets.iter().position(|w| w.kind == "workspaces") {
                bar.start.widgets.insert(i, WidgetSpec::new("winctl"));
            }
        }
        // Caps Lock and the clipboard (chips that show only when there is
        // something to tell) came later: once, before the status glyphs.
        if doc.section("wm").is_none_or(|s| s.get("bar_chips").is_none()) {
            for bar in bars.iter_mut().filter(|b| b.role == Role::Bar) {
                let has = bar.widgets().any(|w| matches!(w.kind.as_str(), "caps" | "clips"));
                if !has && bar.end.widgets.iter().any(|w| w.kind == "tray") {
                    bar.end.widgets.splice(0..0, ["caps", "clips"].map(WidgetSpec::new));
                }
            }
        }
        // The recorder's dot came later still.
        if doc.section("wm").is_none_or(|s| s.get("bar_rec").is_none()) {
            for bar in bars.iter_mut().filter(|b| b.role == Role::Bar) {
                if !bar.widgets().any(|w| w.kind == "rec") && bar.end.widgets.iter().any(|w| w.kind == "tray") {
                    bar.end.widgets.insert(0, WidgetSpec::new("rec"));
                }
            }
        }
        // And what counts time, by the clock.
        if doc.section("wm").is_none_or(|s| s.get("bar_timer").is_none()) {
            for bar in bars.iter_mut().filter(|b| b.role == Role::Bar) {
                if bar.widgets().any(|w| w.kind == "timer") {
                    continue;
                }
                for zone in [&mut bar.start, &mut bar.center, &mut bar.end] {
                    if let Some(i) = zone.widgets.iter().position(|w| w.kind == "clock") {
                        zone.widgets.insert(i + 1, WidgetSpec::new("timer"));
                    }
                }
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

        if let Some(s) = doc.section("remap") {
            cfg.remap = s.keys.iter().filter_map(|(from, to)| crate::keys::Remap::parse(from, &value_to_string(to))).collect();
        }

        // Modules: [module.clock] etc., over the defaults. A file without
        // module sections used to drop them all: no battery, no network.
        let mut modules: Vec<ModuleConfig> = cfg.modules.clone();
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
            s.set("tiled_bars", Value::Bool(d.tiled_bars));
            s.set("border", Value::Num(d.border as f64));
            s.set("rounding", Value::Num(d.rounding as f64));
            s.set("dim_inactive", Value::Bool(d.dim_inactive));
            s.set("dim_strength", Value::Num(d.dim_strength as f64));
            s.set("accent_border", Value::Num(d.accent_border as f64));
            s.set("accent_all", Value::Bool(d.accent_all));
            s.set("inactive_opacity", Value::Num(d.inact_opacity as f64));
            s.set("frame_shadow", Value::Bool(d.frame_shadow));
            s.set("window_blur", Value::Bool(d.window_blur));
            s.set("see_windows", Value::Bool(d.see_windows));
            s.set("glass_fps", Value::Num(d.glass_fps as f64));
        }
        let t = &self.theme;
        {
            let s = doc.section_mut("theme");
            s.set("seed", Value::Str(t.seed.to_hex()));
            s.set("dynamic", Value::Bool(t.dynamic));
            s.set("mode", Value::Str(t.mode.name().into()));
            s.set("scheme", Value::Str(t.scheme.name().into()));
            s.set("palette", Value::Str(t.palette.clone()));
            s.set("palette_day", Value::Str(t.palette_day.clone()));
            if t.pride_seen {
                s.set("pride", Value::Str(t.pride.clone()));
            }
            s.set("palette_accent", Value::Num(t.palette_accent as f64));
            s.set("own_palettes", Value::Str(t.own_palettes.join(";")));
            s.set("accent_index", Value::Num(t.accent_index as f64));
            s.set("bg_saturation", Value::Num(t.bg_saturation as f64));
            s.set("bg_lightness", Value::Num(t.bg_lightness as f64));
            s.set("amoled", Value::Bool(t.amoled));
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
            s.set("language", Value::Str(t.language.clone()));
            s.set("notif_lines", Value::Num(t.notif_lines as f64));
            s.set("dnd", Value::Bool(t.dnd));
            s.set("notif_mark", Value::Str(t.notif_mark.name().into()));
            s.set("notif_icons", Value::Num(t.notif_icons as f64));
            s.set("notif_max", Value::Num(t.notif_max as f64));
            for (key, from) in [("apps_hidden", &t.apps_hidden), ("app_names", &t.app_names)] {
                let all: Vec<String> = from.iter().map(|(a, b)| format!("{a}={}", b.replace(['|', '\n', '"'], " "))).collect();
                s.set(key, Value::Str(all.join("|")));
            }
            s.set("notif_blocked", Value::Str(t.notif_blocked.join(",")));
            s.set("icon_weight", Value::Str(t.icon_weight.name().into()));
            s.set("icon_style", Value::Str(t.icon_style.name().into()));
            s.set("start_tiles", Value::Bool(t.start_tiles));
            s.set("start_style", Value::Str(t.start_style.name().into()));
            s.set("drawer_style", Value::Str(t.drawer_style.name().into()));
            s.set("battery_style", Value::Str(t.battery_style.name().into()));
            s.set("icon_pack", Value::Str(t.icon_pack.clone()));
            s.set("icon_color", Value::Str(t.icon_color.clone()));
            s.set("plate_color", Value::Str(t.plate_color.clone()));
            s.set("icon_fill", Value::Num(t.icon_fill as f64));
            s.set("icon_tint", Value::Str(t.icon_tint.name().into()));
            s.set("icon_plate", Value::Str(t.icon_plate.name().into()));
            s.set("gesture_handle", Value::Bool(t.gesture_handle));
            s.set("handle_width", Value::Num(t.handle_width as f64));
            s.set("handle_height", Value::Num(t.handle_height as f64));
            s.set("nav_height", Value::Num(t.nav_height as f64));
            s.set("handle_color", Value::Str(t.handle_color.clone()));
            s.set("nav_color", Value::Str(t.nav_color.clone()));
            s.set("split_shade", Value::Bool(t.split_shade));
            s.set("tap_sleep", Value::Bool(t.tap_sleep));
            for (key, v) in [("home_icon", t.home_icon), ("drawer_icon", t.drawer_icon), ("drawer_fill", t.drawer_fill)] {
                s.set(key, Value::Num((v as f64 * 100.0).round() / 100.0));
            }
            for (key, v) in [("home_cols", t.home_cols), ("home_rows", t.home_rows), ("drawer_cols", t.drawer_cols)] {
                s.set(key, Value::Num(v as f64));
            }
            s.set("home_locked", Value::Bool(t.home_locked));
            s.set("drawer_labels", Value::Bool(t.drawer_labels));
            s.set("drawer_search", Value::Str(t.drawer_search.id().into()));
            s.set("home_dock", Value::Num(t.home_dock as f64));
            s.set("home_labels", Value::Bool(t.home_labels));
            s.set("desktop_icons", Value::Bool(t.desktop_icons));
            s.set("widget_bg", Value::Str(t.widget_bg.clone()));
            s.set("desktop_size", Value::Num(t.desktop_size as f64));
            s.set("desktop_pack", Value::Bool(t.desktop_pack));
            s.set("desktop_endings", Value::Bool(t.desktop_endings));
            s.set("recents_style", Value::Str(t.recents_style.name().into()));
            s.set("motion", Value::Str(t.motion.id().into()));
            s.set("motion_curve", Value::Str(t.motion_curve.map(|v| format!("{v:.2}")).join(" ")));
            s.set("motion_speed", Value::Num((t.motion_speed as f64 * 100.0).round() / 100.0));
            s.set("music_wave", Value::Bool(t.music_wave));
            s.set("gamepad", Value::Bool(t.gamepad));
            s.set("pad_speed", Value::Num(t.pad_speed as f64));
            s.set("pad_menu", Value::Bool(t.pad_menu));
            s.set("pad_pause", Value::Bool(t.pad_pause));
            s.set("pad_layout", Value::Str(t.pad_layout.clone()));
            s.set("rom_dir", Value::Str(t.rom_dir.clone()));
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
            self.wall.write(|k, v| s.set(k, v));
        }
        {
            let s = doc.section_mut("animations");
            s.set("window_style", Value::Str(self.window_style.name().into()));
            s.set("motion_blur", Value::Num(self.motion_blur as f64));
            s.set("cursor_system", Value::Bool(self.cursor_system));
            s.set("cursor_cutout", Value::Bool(self.cursor_cutout));
            s.set("cursor_stem", Value::Bool(self.cursor_stem));
            s.set("cursor_size", Value::Num(self.cursor_size as f64));
            s.set("cursor_image", Value::Str(self.cursor_image.clone()));
            s.set("cursor_shake", Value::Bool(self.cursor_shake));
            s.set("cursor_shake_size", Value::Num(self.cursor_shake_size as f64));
            s.set("cursor_shake_flips", Value::Num(self.cursor_shake_flips as f64));
            s.set("cursor_tail", Value::Bool(self.cursor_tail));
            s.set("cursor_light", Value::Bool(self.cursor_light));
            s.set("cursor_blur", Value::Num(self.cursor_blur as f64));
            s.set("window_jelly", Value::Num(self.window_jelly as f64));
            s.set("window_glide", Value::Num(self.window_glide as f64));
            s.set("minimize_effect", Value::Str(self.minimize_effect.name().into()));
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
            s.set("awake", Value::Bool(o.awake));
            s.set("scale_chosen", Value::Bool(o.scale_chosen));
            s.set("low_battery", Value::Num(o.low_battery as f64));
            s.set("night_light", Value::Bool(o.night_light));
            s.set("night_warmth", Value::Num(o.night_warmth as f64));
            s.set("night_schedule", Value::Str(crate::output::schedule_name(o.night_schedule)));
            s.set("screen_off", Value::Num(o.screen_off_s as f64));
            s.set("mode", Value::Str(o.mode.clone().unwrap_or_else(|| "auto".into())));
            for m in &o.monitors {
                let s = doc.section_mut(&format!("monitor.{}", m.name));
                if let Some(v) = m.scale {
                    s.set("scale", Value::Num(v as f64));
                }
                if let Some(v) = m.rotation {
                    s.set("rotation", Value::Str(v.name().into()));
                }
                if let Some(v) = &m.mode {
                    s.set("mode", Value::Str(v.clone()));
                }
                if let Some((x, y)) = m.position {
                    s.set("position", Value::Str(format!("{x},{y}")));
                }
            }
        }
        self.input.write(doc.section_mut("input"));
        self.sounds.write(doc.section_mut("sounds"));
        self.saver.write(doc.section_mut("saver"));
        self.fx.write(doc.section_mut("fx"));
        self.access.write(doc.section_mut("access"));
        self.lock.write(doc.section_mut("lock"));
        self.login.write(doc.section_mut("login"));
        self.fetch.write(doc.section_mut("fetch"));
        doc.section_mut("wm").set("update_check", Value::Bool(self.update_check));
        self.auto.write(doc.section_mut("auto"));
        if !self.apps.is_empty() {
            let s = doc.section_mut("apps");
            for (k, v) in &self.apps {
                s.set(k, Value::Str(v.clone()));
            }
        }
        if !self.browser.is_empty() {
            let s = doc.section_mut("browser");
            for (k, v) in &self.browser {
                s.set(k, Value::Str(v.clone()));
            }
        }
        for (id, was) in &self.addons {
            doc.section_mut("addons").set(id, Value::Str(was.clone()));
        }
        if let Some(was) = &self.ultra {
            doc.section_mut("ultra").set("was", Value::Str(was.clone()));
        }
        {
            let s = doc.section_mut("wm");
            s.set("mode", Value::Str(self.window_mode.name().into()));
            s.set("xwayland", Value::Bool(self.xwayland));
            s.set("gap", Value::Num(self.window_gap as f64));
            s.set("workspaces", Value::Num(self.workspaces as f64));
            s.set("focus_follows", Value::Bool(self.focus_follows));
            for (corner, key) in self.hot_corners.iter().zip(CORNER_KEYS) {
                s.set(key, Value::Str(corner.clone()));
            }
            s.set("search_edge", Value::Str(self.search_edge.clone()));
            s.set("search_at", Value::Str(self.search_at.clone()));
            s.set("on_top", Value::Str(self.on_top.join(",")));
            s.set("everywhere", Value::Str(self.everywhere.join(",")));
            s.set("bar_timer", Value::Bool(true));
            s.set("hot_command", Value::Str(self.hot_command.clone()));
            s.set("bar_chips", Value::Bool(true));
            s.set("bar_rec", Value::Bool(true));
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
        for r in &self.remap {
            doc.section_mut("remap").set(&r.from.to_string(), Value::Str(r.target()));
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

    /// Set (or with an empty value drop) one property of a bar's element, now
    /// and in the saved file.
    pub fn set_widget_prop(&mut self, bar: usize, id: &str, key: &str, value: &str) {
        let Some(spec) = self.bars.get_mut(bar) else { return };
        let name = format!("{}.{id}", spec.id);
        for zone in [&mut spec.start, &mut spec.center, &mut spec.end] {
            for w in zone.widgets.iter_mut().filter(|w| w.id == id) {
                w.props.retain(|(k, _)| k != key);
                if !value.is_empty() {
                    w.set(key, value);
                }
            }
        }
        let i = self.widget_props.iter().position(|(k, _)| *k == name).unwrap_or_else(|| {
            self.widget_props.push((name, Vec::new()));
            self.widget_props.len() - 1
        });
        let props = &mut self.widget_props[i].1;
        props.retain(|(k, _)| k != key);
        if !value.is_empty() {
            props.push((key.into(), value.into()));
        }
        self.widget_props.retain(|(_, p)| !p.is_empty());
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

    pub fn to_text(&self) -> String {
        self.to_doc().to_string()
    }

    /// Write atomically; a crash mid-write can never truncate the user's config.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        let text = self.to_doc().to_string();
        if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
            return Ok(());
        }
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

    /// What the bar editor changes, to go back to.
    pub fn desk_look(&self) -> DeskLook {
        DeskLook { bars: self.bars.clone(), widget_props: self.widget_props.clone(), decor: self.decor.clone(), theme: self.theme.clone(), window_gap: self.window_gap, search_edge: self.search_edge.clone(), minimize_effect: self.minimize_effect, window_style: self.window_style }
    }

    pub fn set_desk_look(&mut self, l: DeskLook) {
        self.bars = l.bars;
        self.widget_props = l.widget_props;
        self.decor = l.decor;
        self.theme = l.theme;
        self.window_gap = l.window_gap;
        self.search_edge = l.search_edge;
        self.minimize_effect = l.minimize_effect;
        self.window_style = l.window_style;
    }

    /// The part of `from` that makes a desktop's look: bars, title bars,
    /// start menu, corners and icons. Colours, apps and the rest stay.
    fn take_look(&mut self, from: &Config) {
        self.widget_props = from.widget_props.clone();
        self.decor = from.decor.clone();
        let (t, f) = (&mut self.theme, &from.theme);
        t.start_style = f.start_style;
        t.start_tiles = f.start_tiles;
        t.radius = f.radius;
        t.sharp = f.sharp;
        t.smoothing = f.smoothing;
        t.float_gap = f.float_gap;
        t.icon_weight = f.icon_weight;
        t.icon_style = f.icon_style;
        t.icon_plate = f.icon_plate;
        t.battery_style = f.battery_style;
        t.desktop_icons = f.desktop_icons;
        self.window_gap = from.window_gap;
        self.search_edge = from.search_edge.clone();
        self.minimize_effect = from.minimize_effect;
        self.window_style = from.window_style;
    }

    /// Layouts the user kept (`layouts/own-N.conf` beside the config).
    pub fn own_layouts(dir: &Path) -> Vec<(u32, Config)> {
        let mut out: Vec<(u32, Config)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_str()?.strip_prefix("own-")?.strip_suffix(".conf")?.parse().ok()?;
                Some((n, Config::load(&e.path()).ok()?))
            })
            .collect();
        out.sort_by_key(|o| o.0);
        out
    }

    /// Keep today's look as `own-N.conf`: only the look, nothing private.
    pub fn save_layout(&self, dir: &Path, n: u32) -> Result<(), ConfigError> {
        let mut c = Config::default();
        c.take_look(self);
        c.bars = self.bars.iter().filter(|b| b.role != Role::Status).cloned().collect();
        c.save(&dir.join(format!("own-{n}.conf")))
    }

    /// Put on a kept layout; the pinned apps stay as they are now.
    pub fn apply_layout(&mut self, own: &Config) {
        self.take_look(own);
        self.put_bars(own.bars.iter().filter(|b| b.role != Role::Status).cloned().collect());
        self.apply_widget_props();
    }

    /// The bars of a built-in layout (`LAYOUTS`; a few other names work too).
    pub fn layout_bars(name: &str) -> Option<Vec<BarSpec>> {
        use crate::layout::Edges;
        let zone = |align: Align, kinds: &[&str]| Zone::new(align, kinds.iter().map(|k| WidgetSpec::new(k)).collect());
        // One surface along the whole edge, its elements straight on it.
        let panel = |id: &str, role: Role, edge: Edge, thickness: f32, pad: f32| {
            let mut b = BarSpec { id: id.into(), role, edge, thickness, ..BarSpec::default() };
            b.floating = false;
            b.margin = Edges::default();
            b.padding = if edge.is_vertical() { Edges::symmetric(8.0, pad) } else { Edges::symmetric(pad, 8.0) };
            b.gap = 4.0;
            b.radius = Some(0.0);
            b.bar_bg = true;
            b.item_bg = false;
            b
        };
        // Leafy's dock: only as long as its icons, dodging the windows.
        let dock = || Config::default().bars.into_iter().find(|b| b.role == Role::Dock);
        Some(match name {
            "leafy" | "default" => Config::default().bars,
            "windows11" => {
                let mut bar = panel("main", Role::Taskbar, Edge::Bottom, 52.0, 5.0);
                bar.center = zone(Align::Center, &["launcher", "dock"]);
                bar.end = zone(Align::End, &["music", "tray", "network", "volume", "battery", "clock"]);
                vec![bar]
            }
            "windows" | "taskbar" => {
                let mut bar = panel("main", Role::Taskbar, Edge::Bottom, 44.0, 3.0);
                bar.padding = Edges::symmetric(3.0, 4.0);
                bar.start = zone(Align::Start, &["launcher", "dock"]);
                bar.end = zone(Align::End, &["tray", "network", "volume", "battery", "clock"]);
                vec![bar]
            }
            "macos" => {
                let mut bar = panel("main", Role::Bar, Edge::Top, 30.0, 0.0);
                bar.start = zone(Align::Start, &["launcher", "winctl", "workspaces"]);
                bar.end = zone(Align::End, &["music", "tray", "volume", "network", "battery", "clock"]);
                vec![bar, dock()?]
            }
            "ubuntu" => {
                let mut bar = panel("main", Role::Bar, Edge::Top, 34.0, 0.0);
                bar.start = zone(Align::Start, &["winctl", "workspaces"]);
                bar.center = zone(Align::Center, &["clock"]);
                bar.end = zone(Align::End, &["tray", "network", "volume", "battery"]);
                let mut side = panel("dock", Role::Dock, Edge::Left, 62.0, 8.0);
                side.start = zone(Align::Start, &["dock"]);
                vec![bar, side]
            }
            // The Caelestia shell: everything on one bar down the left side.
            "caelestia" => {
                let mut bar = panel("main", Role::Bar, Edge::Left, 52.0, 6.0);
                bar.gap = 6.0;
                bar.item_bg = true;
                bar.start = zone(Align::Start, &["launcher", "winctl", "workspaces"]);
                bar.center = zone(Align::Center, &["music"]);
                bar.end = zone(Align::End, &["tray", "clock", "network", "volume", "battery", "power"]);
                vec![bar]
            }
            // Plasma 6: a floating panel along the bottom.
            "kde" => {
                let mut bar = panel("main", Role::Taskbar, Edge::Bottom, 48.0, 4.0);
                bar.floating = true;
                bar.margin = Edges::symmetric(6.0, 6.0);
                bar.radius = None;
                bar.start = zone(Align::Start, &["launcher", "workspaces", "dock"]);
                bar.end = zone(Align::End, &["music", "tray", "volume", "network", "battery", "clock"]);
                vec![bar]
            }
            "gnome" => {
                let mut bar = panel("main", Role::Bar, Edge::Top, 34.0, 0.0);
                bar.start = zone(Align::Start, &["winctl", "workspaces"]);
                bar.center = zone(Align::Center, &["clock"]);
                bar.end = zone(Align::End, &["tray", "network", "volume", "battery"]);
                vec![bar, dock()?]
            }
            // One small bar, only as long as it needs to be.
            "minimal" => {
                let mut bar = Config::default().bars.into_iter().next()?;
                bar.length = Length::Fit;
                bar.start = zone(Align::Start, &["launcher"]);
                bar.center = zone(Align::Center, &["clock"]);
                bar.end = zone(Align::End, &["volume", "network", "battery"]);
                vec![bar]
            }
            _ => return None,
        })
    }

    /// Whether the desktop bars are (still) those of layout `name`: the same
    /// edges and elements; sizes and colours may have been changed.
    pub fn uses_layout(&self, name: &str) -> bool {
        let shape = |bars: &[BarSpec]| -> Vec<(Edge, bool, bool, String)> {
            bars.iter()
                .filter(|b| b.role != Role::Status)
                .map(|b| {
                    let kinds = |z: &Zone| z.widgets.iter().map(|w| w.kind.as_str()).collect::<Vec<_>>().join(",");
                    let all = format!("{}|{}|{}", kinds(&b.start), kinds(&b.center), kinds(&b.end));
                    (b.edge, b.floating, b.bar_bg, all)
                })
                .collect()
        };
        Self::layout_bars(name).is_some_and(|b| shape(&b) == shape(&self.bars))
    }

    /// Apply a built-in layout: its bars replace the desktop ones. Kept: the
    /// tablet's status bar, the pinned apps and the other element properties.
    /// The window buttons go to the side that desktop has them on.
    pub fn apply_preset(&mut self, name: &str) -> bool {
        let Some(bars) = Self::layout_bars(name) else { return false };
        self.put_bars(bars);
        let (side, style) = match name {
            "windows" | "windows11" | "taskbar" | "kde" => ("right", "icons"),
            "ubuntu" | "gnome" => ("right", "dots"),
            _ => ("left", "dots"),
        };
        self.decor.side = side.into();
        self.decor.style = style.into();
        self.apply_widget_props();
        // Windows and Plasma: the date under the time. A format of one's own
        // stays.
        const TWO: &str = "%H:%M|%d.%m.%Y";
        let two = matches!(name, "windows" | "windows11" | "taskbar" | "kde");
        for i in 0..self.bars.len() {
            let old = |f: &str| if two { matches!(f, "" | "%H:%M") } else { f == TWO };
            let clocks: Vec<String> = self.bars[i].widgets().filter(|w| w.kind == "clock" && old(w.get("format").unwrap_or(""))).map(|w| w.id.clone()).collect();
            for id in clocks {
                self.set_widget_prop(i, &id, "format", if two { TWO } else { "%H:%M" });
            }
        }
        true
    }

    /// Replace the desktop's bars. Kept: the tablet's bar, the pinned apps.
    fn put_bars(&mut self, mut bars: Vec<BarSpec>) {
        let pins = self
            .bars
            .iter()
            .flat_map(|b| b.widgets())
            .find(|w| w.kind == "dock")
            .and_then(|w| w.get("pinned").map(str::to_string))
            .or_else(|| self.dock_pins.clone())
            .unwrap_or_else(|| DEFAULT_DOCK_PINS.to_string());
        for bar in &mut bars {
            let id = bar.id.clone();
            for zone in [&mut bar.start, &mut bar.center, &mut bar.end] {
                for w in zone.widgets.iter_mut().filter(|w| w.kind == "dock") {
                    w.set("pinned", &pins);
                    // Pins changed by hand are kept per element, and win.
                    let key = format!("{id}.{}", w.id);
                    if let Some((_, props)) = self.widget_props.iter_mut().find(|(k, _)| *k == key) {
                        props.retain(|(k, _)| k != "pinned");
                    }
                }
            }
        }
        self.dock_pins = Some(pins);
        bars.extend(self.bars.iter().filter(|b| b.role == Role::Status).cloned());
        self.bars = bars;
    }

    /// The Android 16/17 status bar used in tablet mode (AOSP SystemUI
    /// `status_bar_height` 24dp, padding 16dp past the rounded corners): the
    /// clock and the notification icons on the left, the system icons on the
    /// right. Flat: no bar or element backgrounds.
    pub fn default_status_bar() -> BarSpec {
        let mut b = BarSpec::default();
        b.id = "status".to_string();
        b.role = Role::Status;
        b.edge = Edge::Top;
        b.thickness = 24.0;
        b.length = Length::Full;
        b.floating = false;
        b.reserve_space = true;
        b.margin = crate::layout::Edges::default();
        b.padding = crate::layout::Edges { left: 16.0, right: 16.0, top: 0.0, bottom: 0.0 };
        b.gap = 0.0;
        b.radius = Some(0.0);
        b.bar_bg = false;
        b.item_bg = false;
        b.start = Zone::new(Align::Start, vec![WidgetSpec::new("clock"), WidgetSpec::new("notifications")]);
        b.center = Zone::new(Align::Center, Vec::new());
        b.end = Zone::new(Align::End, vec![WidgetSpec::new("volume"), WidgetSpec::new("network"), WidgetSpec::new("battery")]);
        b
    }

    /// Give the config a status bar if it has none (old configs, presets).
    /// Returns whether one was added.
    pub fn ensure_status_bar(&mut self) -> bool {
        if self.bars.iter().any(|b| b.role == Role::Status) {
            return false;
        }
        self.bars.push(Self::default_status_bar());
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
    "scheme",
    "accent_index",
    "palette",
    "palette_day",
    "pride",
    "palette_accent",
    "own_palettes",
    "bg_saturation",
    "bg_lightness",
    "amoled",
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
    "language",
    "notif_lines",
    "notif_max",
    "notif_mark",
    "notif_icons",
    "dnd",
    "notif_blocked",
    "apps_hidden",
    "app_names",
    "icon_weight",
    "icon_style",
    "drawer_style",
    "start_style",
    "start_tiles",
    "battery_style",
    "home_labels",
    "home_dock",
    "home_icon",
    "home_cols",
    "home_rows",
    "home_locked",
    "drawer_icon",
    "drawer_cols",
    "drawer_labels",
    "drawer_fill",
    "drawer_search",
    "tap_sleep",
    "split_shade",
    "desktop_icons",
    "desktop_endings",
    "desktop_pack",
    "desktop_size",
    "widget_bg",
    "icon_pack",
    "icon_tint",
    "icon_color",
    "plate_color",
    "icon_fill",
    "icon_plate",
    "gesture_handle",
    "handle_width",
    "handle_height",
    "nav_height",
    "handle_color",
    "nav_color",
    "recents_style",
    "music_wave",
    "motion",
    "motion_curve",
    "motion_speed",
    "gamepad",
    "pad_speed",
    "pad_menu",
    "pad_pause",
    "pad_layout",
    "rom_dir",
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

const DECOR_KEYS: &[&str] = &["mode","side","style","compact","autohide","tiled_bars","border","accent_border","accent_all","rounding","dim_inactive","dim_strength","inactive_opacity","frame_shadow","window_blur","see_windows","glass_fps"];
const WM_KEYS: &[&str] = &["update_check", "mode", "xwayland", "gap", "workspaces", "focus_follows", "hot_corner", "hot_corner_tr", "hot_corner_bl", "hot_corner_br", "hot_command", "search_edge", "search_at", "bar_chips", "bar_rec", "bar_timer", "on_top", "everywhere"];
const CORNER_KEYS: [&str; 4] = ["hot_corner", "hot_corner_tr", "hot_corner_bl", "hot_corner_br"];
const INPUT_KEYS: &[&str] = &[
    "natural_scroll",
    "smooth_wheel",
    "bounce",
    "tap_to_click",
    "disable_while_typing",
    "left_handed",
    "accel",
    "pointer_speed",
    "scroll_speed",
    "repeat_delay",
    "repeat_rate",
    "kb_layout",
    "kb_variant",
    "kb_options",
];
const WALLPAPER_KEYS: &[&str] = &[
    "effect",
    "image",
    "tint",
    "speed",
    "intensity",
    "scale",
    "pointer_ripples",
    "fx",
    "look",
    "fx_music",
    "parallax",
    "pulse",
    "fx_on_battery",
    "per_theme",
    "themed",
    "hidden",
];
const ANIMATION_KEYS: &[&str] = &[
    "window_style",
    "motion_blur",
    "cursor_system",
    "cursor_cutout",
    "cursor_stem",
    "cursor_size",
    "cursor_image",
    "cursor_shake",
    "cursor_shake_size",
    "cursor_shake_flips",
    "cursor_tail",
    "cursor_light",
    "cursor_blur",
    "window_jelly",
    "window_glide",
    "minimize_effect",
];
const OUTPUT_KEYS: &[&str] = &[
    "rotation",
    "auto_rotate",
    "hysteresis_deg",
    "scale",
    "adaptive_sync",
    "mirror",
    "night_light",
    "awake",
    "low_battery",
    "scale_chosen",
    "night_warmth",
    "night_schedule",
    "screen_off",
    "mode",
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
    "opacity",
    "shadow",
    "radius",
    "bar_bg",
    "item_bg",
    "accent_border",
    "accent_bar",
    "border_px",
    "start",
    "center",
    "end",
    // The dock widget's pin list (parsed in `parse_bar`). Missing here, it
    // was also kept as an unknown key and written out a second time.
    "pinned",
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
        } else if sec.name == "input" {
            Some(INPUT_KEYS)
        } else if sec.name == "sounds" {
            Some(&["enabled", "volume", "off", "theme", "music_device"])
        } else if sec.name == "fx" {
            Some(crate::fx::FxConfig::KEYS)
        } else if sec.name == "saver" {
            Some(crate::saver::SaverConfig::KEYS)
        } else if sec.name == "fetch" {
            Some(&["logo", "style", "auto"])
        } else if sec.name == "lock" {
            Some(LockConfig::KEYS)
        } else if sec.name == "login" {
            Some(crate::login::LoginConfig::KEYS)
        } else if sec.name == "access" {
            Some(&["filter", "zoom", "mouse_keys"])
        } else if matches!(sec.name.as_str(), "auto" | "apps" | "browser" | "ultra" | "addons") {
            // Every key: a rule taken off must not come back as an unknown one.
            continue;
        } else if sec.name == "wallpaper" {
            Some(WALLPAPER_KEYS)
        } else if sec.name == "animations" {
            Some(ANIMATION_KEYS)
        } else if sec.name == "output" {
            Some(OUTPUT_KEYS)
        } else if sec.name.starts_with("monitor.") {
            Some(&["scale", "rotation", "mode", "position"])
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
                } else if matches!(sec.name.as_str(), "keys" | "remap") {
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
    spec.opacity = s.get("opacity").and_then(|v| v.as_f32()).map(|v| v.clamp(0.0, 1.0)).or(spec.opacity);
    if let Some(v) = s.get("shadow").and_then(|v| v.as_bool()) {
        spec.shadow = v;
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
    if let Some(v) = s.get("accent_bar").and_then(|v| v.as_bool()) {
        spec.accent_bar = v;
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
    // The bar as it was made before the song moved beside the clock, never
    // edited since: take the new default.
    let kinds = |z: &Zone| z.widgets.iter().map(|w| w.kind.clone()).collect::<Vec<_>>().join(",");
    if spec.id == "main" && kinds(&spec.center) == "clock" && kinds(&spec.end) == "visualizer,music,volume,network,battery,tray" {
        spec.end.widgets.drain(..2);
        spec.center.widgets.push(WidgetSpec::new("music"));
    }
    // Dock pin list lives on the dock widget (`pinned = a,b,c`).
    if let Some(v) = s.get("pinned").and_then(|v| v.as_str()) {
        for zone in [&mut spec.start, &mut spec.center, &mut spec.end] {
            for w in &mut zone.widgets {
                if w.kind == "dock" {
                    w.set("pinned", if v == FORMER_DOCK_PINS { DEFAULT_DOCK_PINS } else { v });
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
    if let Some(o) = bar.opacity {
        s.set("opacity", Value::Num(o as f64));
    }
    if !bar.shadow {
        s.set("shadow", Value::Bool(false));
    }
    if let Some(r) = bar.radius {
        s.set("radius", Value::Num(r as f64));
    }
    s.set("bar_bg", Value::Bool(bar.bar_bg));
    s.set("item_bg", Value::Bool(bar.item_bg));
    s.set("accent_border", Value::Bool(bar.accent_border));
    s.set("accent_bar", Value::Bool(bar.accent_bar));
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
    fn shipped_config_matches_the_defaults() {
        // `assets/leafy.conf` is what packagers and the installer fall back
        // to; it had drifted from the code (other font, no dock pins, glass
        // refraction on), so a fresh install looked different from the
        // defaults everything else assumed.
        let doc = Doc::parse(include_str!("../../../assets/leafy.conf")).expect("shipped config parses");
        // Compared the way `Config::load` hands them out: per-widget props
        // (the clock format) applied to the bars.
        let mut shipped = Config::from_doc(&doc);
        shipped.apply_widget_props();
        let mut fresh = Config::default();
        fresh.apply_widget_props();
        assert_eq!(shipped, fresh);
    }

    #[test]
    fn the_default_preset_is_the_fresh_install_layout() {
        let mut cfg = Config::default();
        cfg.bars.clear();
        assert!(cfg.apply_preset("default"));
        let mut fresh = Config::default();
        fresh.apply_widget_props();
        assert_eq!(cfg.bars, fresh.bars);
    }


    #[test]
    fn themes_effects_and_the_song_by_the_clock_survive_a_round_trip() {
        let mut cfg = Config::default();
        cfg.theme.palette = "nord".into();
        cfg.theme.palette_day = "latte".into();
        cfg.theme.palette_accent = 3;
        cfg.theme.own_palettes = vec!["Noc #101020 #eeeeff #ff8800".into(), "Dzień #ffffff #222222 #3366ff".into()];
        cfg.wall.fx = ["snow".into(), String::new(), "glow".into()];
        cfg.wall.parallax = true;
        cfg.wall.look = "water".into();
        cfg.wall.per_theme = false;
        cfg.wall.remember("nord", "/a b/c,d.png");
        cfg.wall.hidden = vec!["/x.png".into()];
        let text = cfg.to_doc().to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.wall, cfg.wall, "{text}");
        assert_eq!((back.theme.palette, back.theme.palette_day, back.theme.palette_accent, back.theme.own_palettes), (cfg.theme.palette.clone(), cfg.theme.palette_day.clone(), 3, cfg.theme.own_palettes.clone()));

        cfg.lock = LockConfig { tall_clock: true, media: "large".into(), battery: true, date: true, notifs: "apps".into(), on_blank: false, play_on: false };
        cfg.access = AccessConfig { filter: "gray".into(), zoom: 2.5, mouse_keys: true };
        cfg.auto.restore = true;
        cfg.auto.rules = ["time 7:05 > dnd off", "plug > notify-send \"a, b\" 'c > d'; echo # x", "app fire fox > dnd on"].iter().map(|l| Rule::parse(l).unwrap()).collect();
        cfg.hot_corners[3] = "cmd".into();
        cfg.hot_command = "kitty, x".into();
        cfg.search_edge = "bottom".into();
        let back = Config::from_doc(&Doc::parse(&cfg.to_doc().to_string()).unwrap());
        assert_eq!(back.lock, cfg.lock);
        assert_eq!((&back.access, &back.auto, &back.hot_corners, &back.hot_command, &back.search_edge), (&cfg.access, &cfg.auto, &cfg.hot_corners, &cfg.hot_command, &cfg.search_edge));
        cfg.auto.rules.truncate(1);
        assert_eq!(Config::from_doc(&Doc::parse(&cfg.to_doc().to_string()).unwrap()).auto.rules.len(), 1);
        assert!(Rule::parse("time 25:00 > x").is_none() && Rule::parse("app > x").is_none());

        let old = Doc::parse("[bar.main]\ncenter = clock\nend = visualizer, music, volume, network, battery, tray\n").unwrap();
        let bar = &Config::from_doc(&old).bars[0];
        assert_eq!(bar.center.widgets.iter().map(|w| w.kind.as_str()).collect::<Vec<_>>(), ["clock", "timer", "music"]);
        assert_eq!(bar.end.widgets.len(), 7, "with the three chips");
    }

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
    fn the_status_bar_and_the_icon_style_survive_a_round_trip() {
        let mut cfg = Config::default();
        assert!(cfg.ensure_status_bar());
        assert!(!cfg.ensure_status_bar(), "only once");
        cfg.theme.icon_style = IconStyle::Material;
        let text = cfg.to_doc().to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.bars, cfg.bars);
        let status = back.bars.iter().find(|b| b.role == Role::Status).expect("status bar kept");
        assert_eq!(status.thickness, 24.0);
        assert!(!status.item_bg && !status.bar_bg);
        assert_eq!(back.theme.icon_style, IconStyle::Material);
    }

    #[test]
    fn the_input_settings_survive_a_round_trip_and_are_kept_in_range() {
        let mut cfg = Config::default();
        cfg.input.natural_scroll = true;
        cfg.input.tap_to_click = false;
        cfg.input.pointer_speed = -0.4;
        cfg.input.scroll_speed = 1.5;
        cfg.input.repeat_delay = 250;
        cfg.input.repeat_rate = 55;
        cfg.input.kb_layout = "pl".into();
        cfg.cursor_light = true;
        let text = cfg.to_doc().to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.input, cfg.input, "{text}");
        assert!(back.cursor_light);
        // Written once, not kept again as unknown keys.
        assert_eq!(back.to_doc().to_string().matches("natural_scroll").count(), 1);
        let wild = Config::from_doc(&Doc::parse("[input]\npointer_speed = 7\nrepeat_rate = 900\n").unwrap());
        assert_eq!(wild.input.pointer_speed, 1.0);
        assert_eq!(wild.input.repeat_rate, 80);
        assert!(!cfg.input.keyboard_differs(&back.input));
        let mut other = back.input.clone();
        other.repeat_rate = 20;
        assert!(other.keyboard_differs(&back.input));
    }

    #[test]
    fn sounds_and_blocked_apps_survive_a_round_trip() {
        let mut cfg = Config::default();
        cfg.sounds.enabled = false;
        cfg.sounds.volume = 0.4;
        cfg.sounds.off = vec!["volume".into(), "error".into()];
        cfg.theme.notif_blocked = vec!["Steam".into(), "Discord".into()];
        let text = cfg.to_doc().to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.sounds, cfg.sounds, "{text}");
        assert_eq!(back.theme.notif_blocked, cfg.theme.notif_blocked);
        assert_eq!(back.to_doc().to_string().matches("notif_blocked").count(), 1);
        assert!(!back.sounds.plays("notify"), "the master switch silences all");
        let mut on = back.sounds.clone();
        on.enabled = true;
        assert!(on.plays("notify") && !on.plays("volume"));
        assert_eq!(split_list(" a, b,,c ,"), vec!["a", "b", "c"]);
    }

    #[test]
    fn a_turned_screen_stays_turned_after_a_restart() {
        for rotation in [Rotation::R90, Rotation::R180, Rotation::R270, Rotation::Normal] {
            let mut cfg = Config::default();
            cfg.output.rotation = rotation;
            let text = cfg.to_doc().to_string();
            let back = Config::from_doc(&Doc::parse(&text).unwrap());
            assert_eq!(back.output.rotation, rotation, "{text}");
        }
        // Files already written with a bare number.
        let legacy = Config::from_doc(&Doc::parse("[output]\nrotation = 90\n").unwrap());
        assert_eq!(legacy.output.rotation, Rotation::R90);
    }

    #[test]
    fn a_second_screen_keeps_its_own_settings() {
        let mut cfg = Config::default();
        {
            let m = cfg.output.monitor_mut("HDMI-A-1");
            m.scale = Some(1.25);
            m.rotation = Some(Rotation::R270);
            m.mode = Some("1920x1080@60".into());
            m.position = Some((-1920, 120));
        }
        let text = cfg.to_doc().to_string();
        let back = Config::from_doc(&Doc::parse(&text).unwrap());
        assert_eq!(back.output.monitors, cfg.output.monitors, "{text}");
        // Written once, not kept a second time as an unknown section.
        assert_eq!(back.to_doc().to_string().matches("[monitor.HDMI-A-1]").count(), 1);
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
