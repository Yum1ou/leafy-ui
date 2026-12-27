//! Calculator ported from Glitter's `glitter-calc/shell.qml`.
//!
//! Three modes share one 360×700 panel: basic, scientific and a unit
//! converter. The expression parser and unit table are local; currency rates
//! are fetched in the background from a free public API and cached on disk, so
//! conversion keeps working offline with the last known table.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::scene::Corners;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const CURRENCIES: &[&str] = &[
    "USD", "EUR", "GBP", "PLN", "JPY", "CHF", "CAD", "AUD", "CNY", "UAH", "SEK", "CZK",
];

#[derive(Clone, Debug, Default)]
pub struct CurrencyRates {
    pub rates: HashMap<String, f64>,
    pub updated: String,
    pub error: String,
    attempted: bool,
}

#[derive(Clone, Debug)]
pub struct CalcPanel {
    pub open: bool,
    pub expr: String,
    pub result: String,
    /// 0 = basic, 1 = scientific, 2 = unit converter.
    pub mode: usize,
    pub deg: bool,
    pub just_evaluated: bool,
    pub conv_cat: usize,
    pub conv_from: usize,
    pub conv_to: usize,
    pub currency: Arc<Mutex<CurrencyRates>>,
}

impl Default for CalcPanel {
    fn default() -> Self {
        Self {
            open: false,
            currency: Arc::new(Mutex::new(load_rates_cache())),
            expr: String::new(),
            result: String::new(),
            mode: 0,
            deg: true,
            just_evaluated: false,
            conv_cat: 0,
            conv_from: 1,
            conv_to: 3,
        }
    }
}

pub struct UnitCategory {
    pub id: &'static str,
    pub label: &'static str,
    /// (symbol, factor to the category base unit). Temperature is special
    /// cased in `convert`.
    pub units: &'static [(&'static str, f64)],
}

pub const CATEGORIES: &[UnitCategory] = &[
    UnitCategory {
        id: "length",
        label: "Długość",
        units: &[
            ("mm", 0.001),
            ("cm", 0.01),
            ("dm", 0.1),
            ("m", 1.0),
            ("km", 1000.0),
            ("in", 0.0254),
            ("ft", 0.3048),
            ("yd", 0.9144),
            ("mi", 1609.344),
            ("nmi", 1852.0),
        ],
    },
    UnitCategory {
        id: "mass",
        label: "Masa",
        units: &[
            ("mg", 1e-6),
            ("g", 0.001),
            ("dag", 0.01),
            ("kg", 1.0),
            ("t", 1000.0),
            ("oz", 0.028349523125),
            ("lb", 0.45359237),
            ("st", 6.35029318),
        ],
    },
    UnitCategory {
        id: "volume",
        label: "Objętość",
        units: &[
            ("ml", 0.001),
            ("cl", 0.01),
            ("dl", 0.1),
            ("l", 1.0),
            ("m3", 1000.0),
            ("tsp", 0.00492892159375),
            ("tbsp", 0.01478676478125),
            ("floz", 0.0295735295625),
            ("cup", 0.2365882365),
            ("pt", 0.473176473),
            ("qt", 0.946352946),
            ("gal", 3.785411784),
        ],
    },
    UnitCategory {
        id: "area",
        label: "Powierzchnia",
        units: &[
            ("mm2", 1e-6),
            ("cm2", 1e-4),
            ("m2", 1.0),
            ("ha", 10000.0),
            ("km2", 1e6),
            ("in2", 0.00064516),
            ("ft2", 0.09290304),
            ("ac", 4046.8564224),
        ],
    },
    UnitCategory {
        id: "speed",
        label: "Prędkość",
        units: &[("m/s", 1.0), ("km/h", 1.0 / 3.6), ("mph", 0.44704), ("kn", 0.514444)],
    },
    UnitCategory {
        id: "time",
        label: "Czas",
        units: &[
            ("ms", 0.001),
            ("s", 1.0),
            ("min", 60.0),
            ("h", 3600.0),
            ("d", 86400.0),
            ("wk", 604800.0),
        ],
    },
    UnitCategory {
        id: "data",
        label: "Dane",
        units: &[
            ("b", 0.125),
            ("B", 1.0),
            ("KB", 1000.0),
            ("MB", 1e6),
            ("GB", 1e9),
            ("TB", 1e12),
            ("KiB", 1024.0),
            ("MiB", 1048576.0),
            ("GiB", 1073741824.0),
            ("TiB", 1099511627776.0),
            ("kb", 125.0),
            ("Mb", 125000.0),
            ("Gb", 125000000.0),
        ],
    },
    UnitCategory {
        id: "energy",
        label: "Energia",
        units: &[
            ("J", 1.0),
            ("kJ", 1000.0),
            ("cal", 4.184),
            ("kcal", 4184.0),
            ("Wh", 3600.0),
            ("kWh", 3.6e6),
        ],
    },
    UnitCategory {
        id: "pressure",
        label: "Ciśnienie",
        units: &[
            ("Pa", 1.0),
            ("hPa", 100.0),
            ("kPa", 1000.0),
            ("bar", 1e5),
            ("atm", 101325.0),
            ("psi", 6894.757),
            ("mmHg", 133.322),
        ],
    },
    UnitCategory {
        id: "power",
        label: "Moc",
        units: &[("W", 1.0), ("kW", 1000.0), ("KM", 735.49875), ("hp", 745.699872)],
    },
    UnitCategory {
        id: "angle",
        label: "Kąt",
        units: &[
            ("deg", 1.0),
            ("rad", 180.0 / std::f64::consts::PI),
            ("grad", 0.9),
        ],
    },
    UnitCategory {
        id: "temp",
        label: "Temperatura",
        units: &[("C", 0.0), ("F", 0.0), ("K", 0.0)],
    },
    UnitCategory {
        id: "currency",
        label: "Waluty",
        units: &[
            ("USD", 1.0),
            ("EUR", 1.0),
            ("GBP", 1.0),
            ("PLN", 1.0),
            ("JPY", 1.0),
            ("CHF", 1.0),
            ("CAD", 1.0),
            ("AUD", 1.0),
            ("CNY", 1.0),
            ("UAH", 1.0),
            ("SEK", 1.0),
            ("CZK", 1.0),
        ],
    },
];

pub struct CalcLayout {
    pub panel: Rect,
    pub display: Rect,
    pub close: Rect,
    pub tabs: Vec<(Rect, usize, &'static str)>,
    pub sci_keys: Vec<(Rect, String)>,
    pub cats: Vec<(Rect, usize)>,
    pub from_units: Vec<(Rect, usize)>,
    pub to_units: Vec<(Rect, usize)>,
    pub keys: Vec<(Rect, String)>,
}

const BASIC_KEYS: &[&str] = &[
    "C", "DEL", "%", "÷", "7", "8", "9", "×", "4", "5", "6", "−", "1", "2", "3", "+", "±",
    "0", ",", "=",
];

const SCI_KEYS: &[&str] = &[
    "Deg", "sin", "cos", "tan", "π", "ln", "log", "√", "x²", "e", "xʸ", "!", "(", ")", "1/x",
];

pub fn layout_for(panel: &CalcPanel, screen: Rect, scale: f32) -> CalcLayout {
    let w = (360.0 * scale).min(screen.w * 0.86);
    let h = (708.0 * scale).min(screen.h * 0.9);
    let panel_rect = Rect::new(
        screen.x + (screen.w - w) * 0.5,
        screen.y + (screen.h - h) * 0.5,
        w,
        h,
    );
    let display = Rect::new(panel_rect.x, panel_rect.y, panel_rect.w, 150.0 * scale);
    let pad = 18.0 * scale;
    let close = Rect::new(
        display.right() - 38.0 * scale,
        display.y + 14.0 * scale,
        24.0 * scale,
        24.0 * scale,
    );
    let tab_y = display.y + 14.0 * scale;
    let mut tabs = Vec::new();
    let mut x = display.x + 16.0 * scale;
    for (index, (label, width)) in [
        ("Podstawowy", 88.0f32),
        ("Zaawansowany", 104.0),
        ("Przelicznik", 88.0),
    ]
    .into_iter()
    .enumerate()
    {
        tabs.push((
            Rect::new(x, tab_y, width * scale, 28.0 * scale),
            index,
            label,
        ));
        x += (width + 6.0) * scale;
    }

    let mut sci_keys = Vec::new();
    let mut cats = Vec::new();
    let mut from_units = Vec::new();
    let mut to_units = Vec::new();
    let mut content_top = display.bottom() + 12.0 * scale;

    if panel.mode == 1 {
        let gap = 8.0 * scale;
        let cols = 5;
        let key_w = (display.w - pad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32;
        let key_h = 44.0 * scale;
        for (index, label) in SCI_KEYS.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            sci_keys.push((
                Rect::new(
                    display.x + pad + col as f32 * (key_w + gap),
                    content_top + row as f32 * (key_h + gap),
                    key_w,
                    key_h,
                ),
                (*label).to_string(),
            ));
        }
        content_top += 3.0 * key_h + 2.0 * gap + 12.0 * scale;
    } else if panel.mode == 2 {
        let cat = &CATEGORIES[panel.conv_cat];
        // Category chips, 4 columns.
        let gap = 6.0 * scale;
        let cols = 4;
        let chip_w = (display.w - pad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32;
        let chip_h = 26.0 * scale;
        for index in 0..CATEGORIES.len() {
            let col = index % cols;
            let row = index / cols;
            cats.push((
                Rect::new(
                    display.x + pad + col as f32 * (chip_w + gap),
                    content_top + row as f32 * (chip_h + gap),
                    chip_w,
                    chip_h,
                ),
                index,
            ));
        }
        let cat_rows = CATEGORIES.len().div_ceil(cols);
        content_top += cat_rows as f32 * (chip_h + gap) + 2.0 * scale;
        content_top = flow_units(
            &mut from_units,
            display.x + pad,
            content_top,
            display.w - pad * 2.0,
            cat.units.len(),
            scale,
        );
        content_top += 18.0 * scale;
        content_top = flow_units(
            &mut to_units,
            display.x + pad,
            content_top,
            display.w - pad * 2.0,
            cat.units.len(),
            scale,
        );
        content_top += 12.0 * scale;
    }

    // Standard 4×5 keypad, shared by every mode.
    let gap = 10.0 * scale;
    let cols = 4;
    let key_w = (display.w - pad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32;
    let keys_bottom = panel_rect.bottom() - pad;
    let row_h = ((keys_bottom - content_top) - gap * 4.0).max(34.0 * scale) / 5.0;
    let mut keys = Vec::new();
    for (index, label) in BASIC_KEYS.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        keys.push((
            Rect::new(
                display.x + pad + col as f32 * (key_w + gap),
                content_top + row as f32 * (row_h + gap),
                key_w,
                row_h,
            ),
            (*label).to_string(),
        ));
    }

    CalcLayout {
        panel: panel_rect,
        display,
        close,
        tabs,
        sci_keys,
        cats,
        from_units,
        to_units,
        keys,
    }
}

/// Lay unit chips in rows of five and return the y after the last row.
fn flow_units(
    out: &mut Vec<(Rect, usize)>,
    x: f32,
    y: f32,
    width: f32,
    count: usize,
    scale: f32,
) -> f32 {
    let gap = 5.0 * scale;
    let cols = 5;
    let chip_w = (width - gap * (cols as f32 - 1.0)) / cols as f32;
    let chip_h = 24.0 * scale;
    for index in 0..count {
        let col = index % cols;
        let row = index / cols;
        out.push((
            Rect::new(
                x + col as f32 * (chip_w + gap),
                y + row as f32 * (chip_h + gap),
                chip_w,
                chip_h,
            ),
            index,
        ));
    }
    y + count.div_ceil(cols) as f32 * (chip_h + gap)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalcHit {
    Close,
    Mode(usize),
    SciKey(usize),
    ConvCat(usize),
    ConvFrom(usize),
    ConvTo(usize),
    Key(usize),
    Outside,
    Chrome,
}

pub fn hit(layout: &CalcLayout, x: f32, y: f32) -> CalcHit {
    if !layout.panel.contains(x, y) {
        return CalcHit::Outside;
    }
    if layout.close.contains(x, y) {
        return CalcHit::Close;
    }
    for (rect, index, _) in &layout.tabs {
        if rect.contains(x, y) {
            return CalcHit::Mode(*index);
        }
    }
    for (index, (rect, _)) in layout.sci_keys.iter().enumerate() {
        if rect.contains(x, y) {
            return CalcHit::SciKey(index);
        }
    }
    for (rect, index) in &layout.cats {
        if rect.contains(x, y) {
            return CalcHit::ConvCat(*index);
        }
    }
    for (rect, index) in &layout.from_units {
        if rect.contains(x, y) {
            return CalcHit::ConvFrom(*index);
        }
    }
    for (rect, index) in &layout.to_units {
        if rect.contains(x, y) {
            return CalcHit::ConvTo(*index);
        }
    }
    for (index, (rect, _)) in layout.keys.iter().enumerate() {
        if rect.contains(x, y) {
            return CalcHit::Key(index);
        }
    }
    CalcHit::Chrome
}

impl CalcPanel {
    pub fn reset(&mut self) {
        self.expr.clear();
        self.result.clear();
        self.just_evaluated = false;
    }

    pub fn set_mode(&mut self, mode: usize) {
        self.mode = mode.min(2);
        self.reset();
        if self.mode == 2 {
            self.set_category(self.conv_cat);
        }
    }

    pub fn set_category(&mut self, index: usize) {
        let index = index.min(CATEGORIES.len() - 1);
        self.conv_cat = index;
        let (from, to) = match CATEGORIES[index].id {
            "length" => (1, 3),
            "mass" => (3, 1),
            "temp" => (0, 1),
            "currency" => (0, 3),
            _ => (0, 1),
        };
        self.conv_from = from;
        self.conv_to = to;
        self.result = self.calc_conv();
    }

    pub fn set_from(&mut self, index: usize) {
        self.conv_from = index.min(CATEGORIES[self.conv_cat].units.len() - 1);
        self.result = self.calc_conv();
    }

    pub fn set_to(&mut self, index: usize) {
        self.conv_to = index.min(CATEGORIES[self.conv_cat].units.len() - 1);
        self.result = self.calc_conv();
    }

    fn calc_conv(&self) -> String {
        let value = self.expr.trim().replace(',', ".").parse::<f64>().ok();
        let Some(value) = value else {
            return String::new();
        };
        let cat = &CATEGORIES[self.conv_cat];
        let converted = if cat.id == "currency" {
            let rates = self.currency.lock().map(|r| r.clone()).unwrap_or_default();
            convert_currency(cat, self.conv_from, self.conv_to, value, &rates)
        } else {
            convert(cat, self.conv_from, self.conv_to, value)
        };
        converted
            .map(|v| format!("{} {}", fmt(v), cat.units[self.conv_to].0))
            .unwrap_or_else(|| {
                if cat.id == "currency" {
                    leafy_core::i18n::t("No rate").into()
                } else {
                    String::new()
                }
            })
    }

    /// Kick off one background refresh. Cached rates keep working offline.
    pub fn refresh_currency(&self) {
        {
            let Ok(mut rates) = self.currency.lock() else {
                return;
            };
            if rates.attempted {
                return;
            }
            rates.attempted = true;
        }
        let store = self.currency.clone();
        std::thread::spawn(move || {
            let fetched = fetch_rates();
            let Ok(mut rates) = store.lock() else {
                return;
            };
            match fetched {
                Ok((map, updated)) => {
                    rates.rates = map;
                    rates.updated = updated;
                    rates.error.clear();
                    save_rates_cache(&rates);
                }
                Err(e) => rates.error = e,
            }
        });
    }

    pub fn set_currency_rates(&mut self, rates: HashMap<String, f64>) {
        if let Ok(mut store) = self.currency.lock() {
            store.rates = rates;
            store.attempted = true;
        }
        self.result = self.calc_conv();
    }

    /// One key from the on-screen pad (also used by the keyboard).
    pub fn press(&mut self, key: &str) {
        if self.mode == 2 {
            match key {
                "C" => {
                    self.expr.clear();
                    self.result.clear();
                }
                "DEL" => {
                    self.expr.pop();
                    self.result = self.calc_conv();
                }
                "±" => {
                    if self.expr.starts_with('−') {
                        self.expr.remove(0);
                    } else if !self.expr.is_empty() {
                        self.expr.insert(0, '−');
                    }
                    self.result = self.calc_conv();
                }
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "," => {
                    if key == "," && self.expr.contains(',') {
                        return;
                    }
                    self.expr.push_str(key);
                    self.result = self.calc_conv();
                }
                _ => {}
            }
            return;
        }

        match key {
            "C" => {
                self.reset();
                return;
            }
            "DEL" => {
                self.expr.pop();
                self.result = evaluate(&self.expr, self.deg).unwrap_or_default();
                self.just_evaluated = false;
                return;
            }
            "=" => {
                match evaluate(&self.expr, self.deg) {
                    Some(value) => {
                        self.expr = value.clone();
                        self.result.clear();
                        self.just_evaluated = true;
                    }
                    None => self.result = leafy_core::i18n::t("Error").into(),
                }
                return;
            }
            "Deg" | "Rad" => {
                self.deg = !self.deg;
                self.result = evaluate(&self.expr, self.deg).unwrap_or_default();
                return;
            }
            "±" => {
                if self.expr.starts_with('−') {
                    self.expr.remove(0);
                } else if !self.expr.is_empty() {
                    self.expr.insert(0, '−');
                }
                self.result = evaluate(&self.expr, self.deg).unwrap_or_default();
                self.just_evaluated = false;
                return;
            }
            _ => {}
        }
        let insert = match key {
            "×" => "*".to_string(),
            "÷" => "/".to_string(),
            "−" => "-".to_string(),
            "√" => "sqrt(".to_string(),
            "x²" => "^2".to_string(),
            "xʸ" => "^".to_string(),
            "1/x" => "^-1".to_string(),
            "π" => "pi".to_string(),
            "sin" | "cos" | "tan" | "ln" | "log" => format!("{key}("),
            other => other.to_string(),
        };
        let is_operator = "+-*/^%!".contains(insert.chars().next().unwrap_or('x'))
            || matches!(insert.as_str(), ")" | "(");
        if self.just_evaluated && !is_operator {
            self.expr.clear();
        }
        self.just_evaluated = false;
        if (insert == "+" || insert == "-" || insert == "*" || insert == "/")
            && self.expr.ends_with(['+', '-', '*', '/', '^'])
        {
            self.expr.pop();
        }
        self.expr.push_str(&insert);
        self.result = evaluate(&self.expr, self.deg).unwrap_or_default();
    }

    /// Map a typed character to the same keys the pad uses.
    pub fn input(&mut self, ch: char) -> bool {
        match ch {
            '0'..='9' => self.press(&ch.to_string()),
            ',' | '.' => self.press(","),
            '+' => self.press("+"),
            '-' => self.press("−"),
            '*' | 'x' => self.press("×"),
            '/' => self.press("÷"),
            '^' => self.press("xʸ"),
            '%' => self.press("%"),
            '!' => self.press("!"),
            '(' => self.press("("),
            ')' => self.press(")"),
            '=' => self.press("="),
            'p' => self.press("π"),
            'e' => self.press("e"),
            _ => return false,
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &CalcPanel,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !panel.open {
        return;
    }
    let layout = layout_for(panel, screen, scale);
    let rect = layout.panel;
    let radius = (28.0 * scale).max(14.0);
    scene.push_shadow_off(rect, 10.0 * scale,
        radius,
        Color::BLACK.with_alpha(0.35),
        30.0 * scale,
    );
    // Flush top edge and display, rounded bottom — like the Glitter window.
    let corners = Corners {
        tl: 0.0,
        tr: 0.0,
        br: radius,
        bl: radius,
    };
    scene.push_glass_corners(rect, corners, theme.panel_glass(theme.roles.surface, 0.96));
    let display_corners = Corners {
        tl: 0.0,
        tr: 0.0,
        br: 24.0 * scale,
        bl: 24.0 * scale,
    };
    scene.push_solid_corners(
        layout.display,
        display_corners,
        theme.roles.container_low.with_alpha(0.7),
    );

    // Mode tabs, inside the display.
    for (tab, index, label) in &layout.tabs {
        let active = panel.mode == *index;
        scene.push_solid(
            *tab,
            tab.h * 0.5,
            if active {
                theme.roles.primary
            } else {
                theme.roles.container_high.with_alpha(0.55)
            },
        );
        quads.clear();
        let px = 12.0 * scale;
        let width = text.measure(label, 1, px);
        text.layout(
            label,
            1,
            px,
            tab.x + (tab.w - width) * 0.5,
            tab.y + tab.h * 0.5 + 4.0 * scale,
            if active {
                theme.roles.on_primary
            } else {
                theme.roles.on_surface
            },
            quads,
        );
        scene.push_text(quads, Some(*tab));
    }

    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_high.with_alpha(0.6),
    );
    quads.clear();
    text.layout(
        "×",
        0,
        14.0 * scale,
        layout.close.x + 8.0 * scale,
        layout.close.y + layout.close.h * 0.5 + 5.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(layout.close));

    // Display: expression top, result below, right aligned.
    let inner_right = layout.display.right() - 24.0 * scale;
    let mut expr = panel
        .expr
        .replace('*', "×")
        .replace('/', "÷")
        .replace('-', "−")
        .replace("sqrt(", "√(");
    if panel.mode == 2 {
        let unit = CATEGORIES[panel.conv_cat].units[panel.conv_from].0;
        expr = format!("{} {unit}", if expr.is_empty() { "0" } else { &expr });
    }
    let expr_px = if expr.chars().count() > 12 { 30.0 } else { 46.0 } * scale;
    quads.clear();
    let shown = fit(text, if expr.is_empty() { "0" } else { &expr }, expr_px, layout.display.w - 48.0 * scale);
    text.layout(
        &shown,
        1,
        expr_px,
        inner_right - text.measure(&shown, 0, expr_px),
        layout.display.bottom() - 56.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    if !panel.result.is_empty() {
        let result_px = 20.0 * scale;
        let result = fit(text, &panel.result, result_px, layout.display.w - 48.0 * scale);
        text.layout(
            &result,
            1,
            result_px,
            inner_right - text.measure(&result, 0, result_px),
            layout.display.bottom() - 20.0 * scale,
            if panel.result == leafy_core::i18n::t("Error") {
                theme.roles.error
            } else {
                theme.roles.on_surface_variant
            },
            quads,
        );
    }
    scene.push_text(quads, Some(layout.display));

    for (key_rect, label) in &layout.sci_keys {
        scene.push_solid(*key_rect, 12.0 * scale, theme.roles.primary.with_alpha(0.16));
        quads.clear();
        let shown = if label == "Deg" {
            if panel.deg { "Deg" } else { "Rad" }
        } else {
            label
        };
        let px = 14.0 * scale;
        let width = text.measure(shown, 1, px);
        text.layout(
            shown,
            1,
            px,
            key_rect.x + (key_rect.w - width) * 0.5,
            key_rect.y + key_rect.h * 0.5 + px * 0.36,
            theme.roles.primary,
            quads,
        );
        scene.push_text(quads, Some(*key_rect));
    }

    if panel.mode == 2 {
        let cat = &CATEGORIES[panel.conv_cat];
        for (chip, index) in &layout.cats {
            let active = panel.conv_cat == *index;
            scene.push_solid(
                *chip,
                chip.h * 0.5,
                if active {
                    theme.roles.primary
                } else {
                    theme.roles.container_high.with_alpha(0.55)
                },
            );
            quads.clear();
            let label = CATEGORIES[*index].label;
            let px = 11.0 * scale;
            let width = text.measure(label, 1, px);
            text.layout(
                label,
                1,
                px,
                chip.x + (chip.w - width) * 0.5,
                chip.y + chip.h * 0.5 + 4.0 * scale,
                if active {
                    theme.roles.on_primary
                } else {
                    theme.roles.on_surface
                },
                quads,
            );
            scene.push_text(quads, Some(*chip));
        }
        label_at(text, quads, scene, "Z", layout.from_units.first().map(|(r, _)| *r), scale, theme);
        label_at(text, quads, scene, "Na", layout.to_units.first().map(|(r, _)| *r), scale, theme);
        unit_chips(
            &layout.from_units,
            cat,
            panel.conv_from,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        unit_chips(
            &layout.to_units,
            cat,
            panel.conv_to,
            theme,
            text,
            quads,
            scene,
            scale,
        );
    }

    for (key_rect, label) in &layout.keys {
        let (bg, fg) = key_colors(theme, label);
        scene.push_solid(*key_rect, 16.0 * scale, bg);
        quads.clear();
        let px = 20.0 * scale;
        let width = text.measure(label, 0, px);
        text.layout(
            label,
            0,
            px,
            key_rect.x + (key_rect.w - width) * 0.5,
            key_rect.y + key_rect.h * 0.5 + px * 0.36,
            fg,
            quads,
        );
        scene.push_text(quads, Some(*key_rect));
    }
}

fn label_at(
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    label: &str,
    first: Option<Rect>,
    scale: f32,
    theme: &Theme,
) {
    let Some(first) = first else { return };
    quads.clear();
    text.layout(
        label,
        0,
        10.0 * scale,
        first.x,
        first.y - 5.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, None);
}

#[allow(clippy::too_many_arguments)]
fn unit_chips(
    chips: &[(Rect, usize)],
    cat: &UnitCategory,
    selected: usize,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    for (chip, index) in chips {
        let active = selected == *index;
        scene.push_solid(
            *chip,
            chip.h * 0.5,
            if active {
                theme.roles.primary.with_alpha(0.35)
            } else {
                theme.roles.container_high.with_alpha(0.45)
            },
        );
        quads.clear();
        let label = cat.units[*index].0;
        let px = 11.0 * scale;
        let width = text.measure(label, 1, px);
        text.layout(
            label,
            1,
            px,
            chip.x + (chip.w - width) * 0.5,
            chip.y + chip.h * 0.5 + 4.0 * scale,
            if active {
                theme.roles.primary
            } else {
                theme.roles.on_surface
            },
            quads,
        );
        scene.push_text(quads, Some(*chip));
    }
}

fn key_colors(theme: &Theme, label: &str) -> (Color, Color) {
    match label {
        "=" => (theme.roles.primary, theme.roles.on_primary),
        "C" => (theme.roles.error.with_alpha(0.14), theme.roles.error),
        "+" | "−" | "×" | "÷" | "%" | "^" | "xʸ" | "!" | "x²" => (
            theme.roles.primary_container.with_alpha(0.75),
            theme.roles.on_primary_container,
        ),
        "DEL" | "±" => (
            theme.roles.container_high.with_alpha(0.8),
            theme.roles.on_surface,
        ),
        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "," => (
            theme.roles.container_high.with_alpha(0.85),
            theme.roles.on_surface,
        ),
        _ => (
            theme.roles.container_low.with_alpha(0.6),
            theme.roles.on_surface_variant,
        ),
    }
}

fn fit(text: &TextEngine, value: &str, px: f32, max_width: f32) -> String {
    if text.measure(value, 0, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    for ch in value.chars() {
        if text.measure(&format!("{out}{ch}"), 0, px) > max_width {
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn rates_cache_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(
                std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default(),
            )
            .join(".cache")
        });
    base.join("leafyui/rates.tsv")
}

pub(crate) fn load_rates_cache() -> CurrencyRates {
    let Ok(text) = std::fs::read_to_string(rates_cache_path()) else {
        return CurrencyRates::default();
    };
    let mut rates = CurrencyRates::default();
    for line in text.lines() {
        if let Some(updated) = line.strip_prefix("# ") {
            rates.updated = updated.to_string();
            continue;
        }
        let Some((code, value)) = line.split_once('\t') else {
            continue;
        };
        if let Ok(value) = value.parse::<f64>() {
            rates.rates.insert(code.to_string(), value);
        }
    }
    rates
}

fn save_rates_cache(rates: &CurrencyRates) {
    let path = rates_cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = format!("# {}\n", rates.updated);
    for code in CURRENCIES {
        if let Some(value) = rates.rates.get(*code) {
            body.push_str(&format!("{code}\t{value}\n"));
        }
    }
    let _ = std::fs::write(path, body);
}

fn fetch_rates() -> Result<(HashMap<String, f64>, String), String> {
    let urls = [
        "https://open.er-api.com/v6/latest/USD",
        "https://api.frankfurter.app/latest?from=USD",
    ];
    for url in urls {
        let Ok(out) = std::process::Command::new("curl")
            .arg("-fsSL")
            .arg("--max-time")
            .arg("8")
            .arg(url)
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let body = String::from_utf8_lossy(&out.stdout);
        let mut map = HashMap::new();
        map.insert("USD".to_string(), 1.0);
        for code in CURRENCIES {
            let needle = format!("\"{code}\":");
            let Some(pos) = body.find(&needle) else {
                continue;
            };
            let rest = &body[pos + needle.len()..];
            let number: String = rest
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == 'e' || *c == 'E' || *c == '+')
                .collect();
            if let Ok(value) = number.parse::<f64>() {
                map.insert(code.to_string(), value);
            }
        }
        if map.len() >= 5 {
            let updated = body
                .split("\"time_last_update_utc\":\"")
                .nth(1)
                .and_then(|s| s.split('"').next())
                .or_else(|| body.split("\"date\":\"").nth(1).and_then(|s| s.split('"').next()))
                .unwrap_or("online")
                .to_string();
            return Ok((map, updated));
        }
    }
    Err("Brak połączenia z kursami".into())
}

/// For the search: the rates into the cache, or nothing.
pub(crate) fn fetch_and_save_rates() {
    if let Ok((rates, updated)) = fetch_rates() {
        let mut all = CurrencyRates::default();
        (all.rates, all.updated) = (rates, updated);
        save_rates_cache(&all);
    }
}

pub(crate) fn convert_currency(
    cat: &UnitCategory,
    from: usize,
    to: usize,
    amount: f64,
    rates: &CurrencyRates,
) -> Option<f64> {
    let from_code = cat.units.get(from)?.0;
    let to_code = cat.units.get(to)?.0;
    let from_rate = rates.rates.get(from_code)?;
    let to_rate = rates.rates.get(to_code)?;
    if *from_rate <= 0.0 {
        return None;
    }
    Some(amount / from_rate * to_rate)
}

pub(crate) fn convert(cat: &UnitCategory, from: usize, to: usize, amount: f64) -> Option<f64> {
    if cat.id == "temp" {
        let c = match from {
            0 => amount,
            1 => (amount - 32.0) * 5.0 / 9.0,
            _ => amount - 273.15,
        };
        return Some(match to {
            0 => c,
            1 => c * 9.0 / 5.0 + 32.0,
            _ => c + 273.15,
        });
    }
    let base = amount * cat.units.get(from)?.1;
    Some(base / cat.units.get(to)?.1)
}

pub(crate) fn fmt(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let a = v.abs();
    if a != 0.0 && (a >= 1e12 || a < 1e-6) {
        return format!("{v:.6e}");
    }
    let rounded = format!("{v:.10}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".into()
    } else {
        trimmed.to_string()
    }
}

/// Evaluate `2+2`, `sin(30)`, `2^10`, `5!`, `50%`. Returns a display string
/// with a decimal comma, or None when the expression is incomplete/invalid.
pub fn evaluate(input: &str, deg: bool) -> Option<String> {
    let src: Vec<char> = input
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            'π' => 'p',
            ',' => '.',
            c => c,
        })
        .filter(|c| !c.is_whitespace())
        .collect();
    if src.is_empty() {
        return None;
    }
    let mut parser = Parser {
        s: &src,
        i: 0,
        deg,
    };
    let value = parser.expr()?;
    if parser.i != src.len() || !value.is_finite() {
        return None;
    }
    let rounded = (value * 1e10).round() / 1e10;
    Some(if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}").replace('.', ",")
    })
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    deg: bool,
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
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
            } else if self.eat('/') {
                v /= self.unary()?;
            } else {
                return Some(v);
            }
        }
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            Some(-self.unary()?)
        } else if self.eat('+') {
            self.unary()
        } else {
            self.power()
        }
    }
    fn power(&mut self) -> Option<f64> {
        let base = self.postfix()?;
        if self.eat('^') {
            Some(base.powf(self.unary()?))
        } else {
            Some(base)
        }
    }
    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.atom()?;
        loop {
            if self.eat('!') {
                v = factorial(v)?;
            } else if self.eat('%') {
                v /= 100.0;
            } else {
                return Some(v);
            }
        }
    }
    fn atom(&mut self) -> Option<f64> {
        if self.eat('(') {
            let v = self.expr()?;
            return if self.eat(')') { Some(v) } else { None };
        }
        if self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
            let start = self.i;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || c == '.')
            {
                self.i += 1;
            }
            return self.s[start..self.i]
                .iter()
                .collect::<String>()
                .parse()
                .ok();
        }
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.i += 1;
        }
        if start == self.i {
            return None;
        }
        let name: String = self.s[start..self.i].iter().collect();
        match name.as_str() {
            "pi" => return Some(std::f64::consts::PI),
            "e" => return Some(std::f64::consts::E),
            _ => {}
        }
        let value = if self.eat('(') {
            let v = self.expr()?;
            if !self.eat(')') {
                return None;
            }
            v
        } else {
            self.power()?
        };
        let to_rad = |v: f64| if self.deg { v.to_radians() } else { v };
        let from_rad = |v: f64| if self.deg { v.to_degrees() } else { v };
        match name.as_str() {
            "sin" => Some(to_rad(value).sin()),
            "cos" => Some(to_rad(value).cos()),
            "tan" => Some(to_rad(value).tan()),
            "asin" => Some(from_rad(value.asin())),
            "acos" => Some(from_rad(value.acos())),
            "atan" => Some(from_rad(value.atan())),
            "ln" => Some(value.ln()),
            "log" => Some(value.log10()),
            "sqrt" => Some(value.sqrt()),
            "abs" => Some(value.abs()),
            "exp" => Some(value.exp()),
            _ => None,
        }
    }
}

fn factorial(value: f64) -> Option<f64> {
    if value < 0.0 || value > 170.0 || value.fract() != 0.0 {
        return None;
    }
    let mut out = 1.0;
    for n in 2..=value as u32 {
        out *= n as f64;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_uses_live_or_cached_rates() {
        let mut c = CalcPanel::default();
        let currency = CATEGORIES.iter().position(|cat| cat.id == "currency").unwrap();
        c.set_category(currency);
        c.expr = "100".into();
        let mut rates = HashMap::new();
        rates.insert("USD".to_string(), 1.0);
        rates.insert("PLN".to_string(), 3.65);
        c.set_currency_rates(rates);
        c.set_from(0);
        c.set_to(3);
        assert_eq!(c.result, "365 PLN");
    }

    #[test]
    fn arithmetic_and_functions() {
        assert_eq!(evaluate("2+2", true).as_deref(), Some("4"));
        assert_eq!(evaluate("2+2*3", true).as_deref(), Some("8"));
        assert_eq!(evaluate("(3+4)*2", true).as_deref(), Some("14"));
        assert_eq!(evaluate("2^10", true).as_deref(), Some("1024"));
        assert_eq!(evaluate("10/4", true).as_deref(), Some("2,5"));
        assert_eq!(evaluate("5!", true).as_deref(), Some("120"));
        assert_eq!(evaluate("50%", true).as_deref(), Some("0,5"));
        assert_eq!(evaluate("sqrt(9)", true).as_deref(), Some("3"));
        assert_eq!(evaluate("sin(30)", true).as_deref(), Some("0,5"));
        assert_eq!(evaluate("2+", true), None);
        assert_eq!(evaluate("1/0", true), None);
    }

    #[test]
    fn keys_build_expressions() {
        let mut c = CalcPanel::default();
        for key in ["1", "2", "÷", "3", "="] {
            c.press(key);
        }
        assert_eq!(c.expr, "4");
        c.press("C");
        c.press("2");
        c.press("+");
        c.press("2");
        assert_eq!(c.result, "4");
    }

    #[test]
    fn converter_matches_glitter_units() {
        let mut c = CalcPanel::default();
        c.set_mode(2);
        c.expr = "1".into();
        assert_eq!(c.calc_conv(), "0.01 m");
        c.expr = "100".into();
        c.set_category(11);
        c.set_from(0);
        c.set_to(1);
        assert_eq!(c.calc_conv(), "212 F");
        c.set_category(6);
        c.expr = "1".into();
        c.set_from(1);
        c.set_to(0);
        assert_eq!(c.calc_conv(), "8 b");
    }

    #[test]
    fn layout_fits_every_key_and_mode() {
        let mut c = CalcPanel::default();
        for mode in 0..3 {
            c.mode = mode;
            let l = layout_for(&c, Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
            assert_eq!(l.keys.len(), 20);
            for (rect, _) in l.keys.iter().chain(l.sci_keys.iter()) {
                assert!(l.panel.contains(rect.x, rect.y), "mode {mode}: {rect:?}");
                assert!(rect.right() <= l.panel.right() + 0.1);
                assert!(rect.bottom() <= l.panel.bottom() + 0.1);
            }
            if mode == 2 {
                for cat in 0..CATEGORIES.len() {
                    c.conv_cat = cat;
                    let l = layout_for(&c, Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
                    assert_eq!(l.cats.len(), CATEGORIES.len());
                    for (rect, _) in l.cats.iter().chain(l.from_units.iter()).chain(l.to_units.iter()) {
                        assert!(l.panel.contains(rect.x, rect.y), "cat {cat}: {rect:?}");
                        assert!(rect.right() <= l.panel.right() + 0.1);
                    }
                    for (rect, _) in &l.keys {
                        assert!(rect.bottom() <= l.panel.bottom() + 0.1, "cat {cat}: {rect:?}");
                    }
                }
                c.conv_cat = 0;
            }
        }
    }
}
