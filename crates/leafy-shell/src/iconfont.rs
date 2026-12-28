//! Phosphor icon font: every flat icon in the shell is a `.ttf` glyph.
//!
//! The font is embedded, so no theme, no SVG and no PNG is needed for the
//! status bar, the dock fallbacks or the launcher mark. Two weights ship:
//! Fill (default) and Bold, picked in Settings → Appearance → Icon weight.
//!
//! Glyphs are drawn through the text engine, so they share its atlas, its
//! cache and its colour control. The battery is the one exception: it uses the
//! Regular empty-battery outline and a level fill drawn inside it.

use crate::Color;
use leafy_core::config::{IconStyle, IconWeight};
use leafy_render::{Corners, Rect, Scene, TextEngine};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Text face id for the bold label inside the battery (see `fonts`).
pub const FONT_BOLD: u8 = 2;

/// Font ids 0..3 belong to the text faces (see `fonts`); icons use 4..=6.
pub const FILL: u8 = 4;
pub const BOLD: u8 = 5;
/// Regular weight. Only the battery outline uses it, so the level fill reads
/// the same in both icon weights.
pub const REGULAR: u8 = 6;

/// Google Material Symbols Rounded (Apache-2.0): static outline and filled
/// instances (opsz 24, wght 500), subset to the icons below
/// (`tools/icons/README.md`).
pub const MAT_OUTLINE: u8 = 7;
pub const MAT_FILL: u8 = 8;
/// Android 16/17 status bar shapes from AOSP on one grid (Wi-Fi arcs).
pub const ANDROID: u8 = 9;

const MAT_OUTLINE_TTF: &[u8] = include_bytes!("../assets/fonts/MaterialSymbolsRounded.ttf");
const MAT_FILL_TTF: &[u8] = include_bytes!("../assets/fonts/MaterialSymbolsRounded-Fill.ttf");
const ANDROID_TTF: &[u8] = include_bytes!("../assets/fonts/LeafyAndroid.ttf");

/// The icon family in use (`[theme] icon_style`); set by the shell, read by
/// every draw call so the call sites keep passing Phosphor codepoints.
static STYLE: AtomicU8 = AtomicU8::new(0);

pub fn set_style(style: IconStyle) {
    STYLE.store(style as u8, Ordering::Relaxed);
    leafy_apps::icon::set_faces(app_face);
}

/// The battery saver is on; set beside the style, for every battery drawn.
static SAVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_saver(on: bool) {
    SAVER.store(on, Ordering::Relaxed);
}

pub fn saver() -> bool {
    SAVER.load(Ordering::Relaxed)
}

pub fn style() -> IconStyle {
    if STYLE.load(Ordering::Relaxed) == IconStyle::Material as u8 {
        IconStyle::Material
    } else {
        IconStyle::Phosphor
    }
}

/// Filled or outlined Material icons (`[theme] icon_weight`) in the apps.
static FILLED: AtomicBool = AtomicBool::new(true);

pub fn set_filled(weight: IconWeight) {
    FILLED.store(weight == IconWeight::Fill, Ordering::Relaxed);
}

/// The apps' icons in the style chosen: Phosphor always as strokes.
fn app_face(ch: char) -> (char, u8) {
    resolve(ch, BOLD, FILLED.load(Ordering::Relaxed))
}

/// Material Symbols icons with no Phosphor counterpart (Android-only UI:
/// the back arrow, status bar notification icons).
pub mod mat {
    pub const CHEVRON_LEFT: char = '\u{e5cb}';
    pub const CHAT: char = '\u{e0b7}';
    pub const MAIL: char = '\u{e158}';
    pub const DOWNLOAD: char = '\u{f090}';
    pub const SPORTS_ESPORTS: char = '\u{ea28}';
    pub const APPS: char = '\u{e5c3}';
    pub const BUBBLE: char = '\u{ef83}';
    pub const OPEN_IN_NEW: char = '\u{e89e}';
    pub const VERTICAL_SPLIT: char = '\u{e949}';
    pub const SPLITSCREEN: char = '\u{f06d}';
    pub const INFO: char = '\u{e88e}';
    pub const CLEAR_ALL: char = '\u{e0b8}';
    pub const MEMORY: char = '\u{e322}';
    pub const CLOSE: char = '\u{e5cd}';
    pub const SEARCH: char = '\u{e8b6}';
    pub const ARROW_LEFT: char = '\u{e314}';
    pub const ARROW_RIGHT: char = '\u{e315}';
    // On-screen keyboard.
    pub const BACKSPACE: char = '\u{e14a}';
    pub const KEYBOARD_RETURN: char = '\u{e31b}';
    pub const SHIFT: char = '\u{e5f2}';
    pub const SHIFT_LOCK: char = '\u{f7ae}';
    pub const KEYBOARD_HIDE: char = '\u{e31a}';
    pub const KEYBOARD: char = '\u{e312}';
    pub const LANGUAGE: char = '\u{f4cd}';
    pub const ALL: [char; 24] = [
        CHEVRON_LEFT, CHAT, MAIL, DOWNLOAD, SPORTS_ESPORTS, APPS, BUBBLE, OPEN_IN_NEW, VERTICAL_SPLIT,
        SPLITSCREEN, INFO, CLEAR_ALL, MEMORY, CLOSE, SEARCH, ARROW_LEFT, ARROW_RIGHT, BACKSPACE,
        KEYBOARD_RETURN, SHIFT, SHIFT_LOCK, KEYBOARD_HIDE, KEYBOARD, LANGUAGE,
    ];
}

/// Android 17's Wi-Fi that is off (`ic_signal_wifi_off`): the arcs of the
/// status bar's own, crossed out. Material Symbols has the older wedge.
const NO_WIFI: char = '\u{e006}';

/// One of AOSP's own drawables (`LeafyAndroid.ttf`): the auto-rotate tile.
pub fn draw_android(scene: &mut Scene, text: &mut TextEngine, area: Rect, cp: char, color: Color) {
    let _ = draw_ink(scene, text, area, cp, ANDROID, color);
}

/// One four-pointed star, the same in every icon style ([`draw_shape`]).
pub const SPARK: char = '\u{e6a4}';

/// Repeat one: a bare 1 in the middle of the repeat arrows, `size` big.
pub fn repeat_one(scene: &mut Scene, text: &mut TextEngine, button: Rect, size: f32, color: Color) {
    let px = size * 0.46;
    let w = text.measure("1", crate::fonts::BOLD, px);
    let mut quads = Vec::new();
    text.layout("1", crate::fonts::BOLD, px, button.x + (button.w - w) * 0.5, button.y + button.h * 0.5 + px * 0.36, color, &mut quads);
    scene.push_text(&quads, Some(button));
}

/// Draw a plain filled shape, whatever icon style is chosen.
pub fn draw_shape(scene: &mut Scene, text: &mut TextEngine, area: Rect, cp: char, color: Color) {
    let _ = draw_ink(scene, text, area, cp, font_for(IconWeight::Fill), color);
}

/// Draw a Material Symbols codepoint (`mat::*` or a `material()` result).
pub fn draw_mat(scene: &mut Scene, text: &mut TextEngine, area: Rect, cp: char, filled: bool, color: Color) {
    let _ = draw_ink(scene, text, area, cp, if filled { MAT_FILL } else { MAT_OUTLINE }, color);
}

/// The Material Symbols codepoint standing in for a Phosphor glyph. Only
/// codepoints present in both subset files are used.
pub fn material(ch: char) -> Option<char> {
    use glyph::*;
    Some(match ch {
        BATTERY_EMPTY => '\u{f30d}',      // battery_android_0
        BELL => '\u{e7f4}',               // notifications
        POWER => '\u{e8ac}',              // power_settings_new
        WIFI_HIGH => '\u{e1d8}',          // signal_wifi_4_bar
        WIFI_SLASH => '\u{e1da}',         // signal_wifi_off
        SPEAKER_SLASH => '\u{e04f}',      // volume_off
        SPEAKER_LOW => '\u{e04d}',        // volume_down
        SPEAKER_HIGH => '\u{e050}',       // volume_up
        CARET_DOWN => '\u{e313}',         // keyboard_arrow_down
        MAGNIFYING_GLASS => '\u{e8b6}',   // search
        GEAR => '\u{e8b8}',               // settings
        SPARKLE => '\u{e65f}',            // auto_awesome
        TERMINAL => '\u{eb8e}',           // terminal
        FOLDER => '\u{e2c7}',             // folder
        GLOBE => '\u{e894}',              // language
        SQUARES => '\u{e9b0}',            // grid_view
        BLUETOOTH => '\u{e1a7}',          // bluetooth
        MOON => '\u{e51c}',               // dark_mode
        SUN => '\u{e518}',                // light_mode
        PENCIL => '\u{e3c9}',             // edit
        CHECK => '\u{e5ca}',              // check
        LOCK => '\u{e897}',               // lock
        CAMERA => '\u{e412}',             // photo_camera
        PLAY => '\u{e037}',               // play_arrow
        PAUSE => '\u{e034}',              // pause
        SKIP_FORWARD => '\u{e044}',       // skip_next
        SKIP_BACK => '\u{e045}',          // skip_previous
        MINUS => '\u{e15b}',              // remove
        PLUS => '\u{e145}',               // add
        MUSIC_NOTES => '\u{e405}',        // music_note
        PALETTE => '\u{e40a}',            // palette
        IMAGE => '\u{e3f4}',              // image
        DESKTOP => '\u{e30c}',            // desktop_windows
        SLIDERS => '\u{e429}',            // tune
        EYEDROPPER => '\u{e3b8}',         // colorize
        LEAF => '\u{ea35}',               // eco
        CLIPBOARD => '\u{e14f}',          // content_paste
        X => '\u{e5cd}',                  // close
        HEART => '\u{e87d}',              // favorite
        SHUFFLE => '\u{e043}',            // shuffle
        REPEAT => '\u{e040}',             // repeat
        VINYL_RECORD => '\u{e019}',       // album
        MICROPHONE_STAGE => '\u{e029}',   // mic
        ARROW_LEFT => '\u{e5c4}',         // arrow_back
        CARET_RIGHT => '\u{e5cc}',        // chevron_right
        WAVEFORM => '\u{e1b8}',           // graphic_eq
        QUOTES => '\u{ec0b}',             // lyrics
        ARROW_CLOCKWISE => '\u{f053}',    // restart_alt
        SIGN_OUT => '\u{e9ba}',           // logout
        BROOM => '\u{e28d}',              // mop
        AIRPLANE => '\u{e195}',           // airplanemode_active
        COFFEE => '\u{efef}',             // coffee
        BELL_SLASH => '\u{e644}',         // do_not_disturb_on
        CIRCLE_HALF => '\u{e891}',        // invert_colors
        MOON_STARS => '\u{f03d}',         // nightlight
        DEVICE_ROTATE => '\u{e1c1}',      // screen_rotation
        LIGHTNING => '\u{ea0b}',          // bolt
        SPEAKER_HIFI => '\u{e32d}',       // speaker
        GAME_CONTROLLER => '\u{ea28}',    // sports_esports
        BLUETOOTH_SLASH => '\u{e1a9}',    // bluetooth_disabled
        // Used by the apps only.
        '\u{e038}' => '\u{e166}', // undo
        '\u{e03e}' => '\u{e5db}', // arrow_downward
        '\u{e05c}' => '\u{e258}', // vertical_align_bottom
        '\u{e06c}' => '\u{e5c8}', // arrow_forward
        '\u{e08e}' => '\u{e5d8}', // arrow_upward
        '\u{e094}' => '\u{e41a}', // rotate_right
        '\u{e098}' => '\u{e8d5}', // swap_vert
        '\u{e0a2}' => '\u{f1ce}', // open_in_full
        '\u{e0a4}' => '\u{e89f}', // open_with
        '\u{e0ae}' => '\u{e14a}', // backspace
        '\u{e10a}' => '\u{ebcc}', // calendar_month
        '\u{e138}' => '\u{e5cb}', // chevron_left
        '\u{e13c}' => '\u{e316}', // keyboard_arrow_up
        '\u{e18a}' => '\u{ef4a}', // circle
        '\u{e1a0}' => '\u{e8b3}', // history
        '\u{e1ca}' => '\u{e14d}', // content_copy
        '\u{e1fe}' => '\u{e5d3}', // more_horiz
        '\u{e20c}' => '\u{f090}', // download
        '\u{e212}' => '\u{e8fb}', // eject
        '\u{e21e}' => '\u{e6d0}', // ink_eraser
        '\u{e220}' => '\u{e8f4}', // visibility
        '\u{e224}' => '\u{e8f5}', // visibility_off
        '\u{e230}' => '\u{e66d}', // draft
        '\u{e23a}' => '\u{e873}', // description
        '\u{e244}' => '\u{e153}', // flag
        '\u{e248}' => '\u{e161}', // save
        '\u{e256}' => '\u{e2c8}', // folder_open
        '\u{e25e}' => '\u{e2cc}', // create_new_folder
        '\u{e298}' => '\u{e925}', // pan_tool
        '\u{e29e}' => '\u{f80e}', // hard_drive
        '\u{e2c6}' => '\u{e88a}', // home
        '\u{e2ce}' => '\u{e88e}', // info
        '\u{e2e2}' => '\u{e250}', // link
        '\u{e2f0}' => '\u{e5d2}', // menu
        '\u{e30e}' => '\u{e900}', // zoom_out
        '\u{e310}' => '\u{e8ff}', // zoom_in
        '\u{e326}' => '\u{e31d}', // mic
        '\u{e32e}' => '\u{ef5b}', // monitor
        '\u{e33c}' => '\u{e405}', // music_note
        '\u{e348}' => '\u{e66d}', // note
        '\u{e392}' => '\u{e23a}', // format_color_fill
        '\u{e3b6}' => '\u{eb58}', // percent
        '\u{e3e2}' => '\u{e6aa}', // keep
        '\u{e3ee}' => '\u{e837}', // radio_button_checked
        '\u{e3f0}' => '\u{eb54}', // rectangle
        '\u{e3f8}' => '\u{e041}', // repeat_one
        '\u{e46a}' => '\u{e838}', // star
        '\u{e46c}' => '\u{e047}', // stop
        '\u{e044}' => '\u{e25b}', // wrap_text
        '\u{e48a}' => '\u{e262}', // text_fields
        '\u{e4a6}' => '\u{e872}', // delete
        '\u{e538}' => '\u{ea5f}', // calculate
        '\u{e006}' => '\u{e855}', // alarm
        '\u{e328}' => '\u{e02b}', // mic_off
        '\u{e4da}' => '\u{e04b}', // videocam
        '\u{ee40}' => '\u{e110}', // nutrition
        '\u{e808}' => '\u{efde}', // battery_saver
        '\u{e2d8}' => '\u{e312}', // keyboard
        '\u{e63e}' => '\u{f1fc}', // sticky_note_2
        '\u{e69a}' => '\u{f74d}', // select
        '\u{e6aa}' => '\u{e03d}', // queue_music
        '\u{e6ac}' => '\u{e05f}', // playlist_play
        '\u{e6b6}' => '\u{f31e}', // wand_stars
        '\u{e6b8}' => '\u{e8d4}', // swap_horiz
        '\u{e6d2}' => '\u{f41e}', // diagonal_line
        '\u{e6ee}' => '\u{e262}', // text_fields
        '\u{e6f0}' => '\u{e3ae}', // brush
        '\u{e702}' => '\u{e415}', // picture_as_pdf
        '\u{e792}' => '\u{e02c}', // movie
        '\u{e7c8}' => '\u{f82f}', // arrow_selector_tool
        '\u{e836}' => '\u{e413}', // photo_library
        '\u{e83c}' => '\u{e8d4}', // swap_horiz
        '\u{e914}' => '\u{e86f}', // code
        '\u{e958}' => '\u{eb2c}', // folder_zip
        '\u{ea20}' => '\u{eb82}', // audio_file
        '\u{ea22}' => '\u{eb87}', // video_file
        '\u{ea24}' => '\u{efa2}', // imagesmode
        '\u{ea48}' => '\u{e982}', // approval
        '\u{eadc}' => '\u{e6b1}', // checklist
        '\u{eae0}' => '\u{e14e}', // content_cut
        '\u{eb42}' => '\u{e3e9}', // gradient
        '\u{ebe4}' => '\u{f866}', // function
        '\u{ec8e}' => '\u{e425}', // timer
        '\u{eca8}' => '\u{e01a}', // artist
        '\u{edc6}' => '\u{eb03}', // lasso_select
        _ => return None,
    })
}

/// The glyph and face that draw `ch` in the current style.
fn resolve(ch: char, phosphor: u8, filled: bool) -> (char, u8) {
    if style() == IconStyle::Material {
        if ch == glyph::WIFI_SLASH {
            return (NO_WIFI, ANDROID);
        }
        if let Some(m) = material(ch) {
            return (m, if filled { MAT_FILL } else { MAT_OUTLINE });
        }
    }
    (ch, phosphor)
}

const FILL_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor-Fill.ttf");
const BOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor-Bold.ttf");
const REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor.ttf");

/// Phosphor codepoints (identical in every weight).
pub mod glyph {
    pub const BATTERY_EMPTY: char = '\u{e0be}';
    pub const BELL: char = '\u{e0ce}';
    pub const POWER: char = '\u{e3da}';
    pub const WIFI_HIGH: char = '\u{e4ea}';
    pub const WIFI_SLASH: char = '\u{e4f2}';
    pub const SPEAKER_SLASH: char = '\u{e45a}';
    pub const SPEAKER_LOW: char = '\u{e44c}';
    pub const SPEAKER_HIGH: char = '\u{e44a}';
    pub const CARET_DOWN: char = '\u{e136}';
    pub const MAGNIFYING_GLASS: char = '\u{e30c}';
    pub const GEAR: char = '\u{e270}';
    pub const SPARKLE: char = '\u{e6a2}';
    pub const TERMINAL: char = '\u{eae8}';
    pub const FOLDER: char = '\u{e25a}';
    pub const GLOBE: char = '\u{e288}';
    pub const SQUARES: char = '\u{e464}';
    pub const BLUETOOTH: char = '\u{e0da}';
    pub const BLUETOOTH_SLASH: char = '\u{e0de}';
    pub const TROPHY: char = '\u{e67e}';
    pub const MOON: char = '\u{e330}';
    pub const SUN: char = '\u{e472}';
    pub const PENCIL: char = '\u{e3b4}';
    pub const CHECK: char = '\u{e182}';
    pub const LOCK: char = '\u{e2fa}';
    pub const CAMERA: char = '\u{e10e}';
    pub const PLAY: char = '\u{e3d0}';
    pub const PAUSE: char = '\u{e39e}';
    pub const SKIP_FORWARD: char = '\u{e5a6}';
    pub const SKIP_BACK: char = '\u{e5a4}';
    pub const MINUS: char = '\u{e32a}';
    pub const PLUS: char = '\u{e3d4}';
    pub const MUSIC_NOTES: char = '\u{e340}';
    pub const PALETTE: char = '\u{e6c8}';
    pub const IMAGE: char = '\u{e2ca}';
    pub const DESKTOP: char = '\u{e560}';
    pub const SLIDERS: char = '\u{e434}';
    pub const EYEDROPPER: char = '\u{e568}';
    pub const LEAF: char = '\u{e2da}';
    pub const CLIPBOARD: char = '\u{e196}';
    pub const X: char = '\u{e4f6}';
    pub const HEART: char = '\u{e2a8}';
    pub const SHUFFLE: char = '\u{e422}';
    pub const REPEAT: char = '\u{e3f6}';
    pub const VINYL_RECORD: char = '\u{ecac}';
    pub const MICROPHONE_STAGE: char = '\u{e75c}';
    pub const ARROW_LEFT: char = '\u{e058}';
    pub const CARET_RIGHT: char = '\u{e13a}';
    pub const WAVEFORM: char = '\u{e802}';
    pub const QUOTES: char = '\u{e660}';
    pub const ARROW_CLOCKWISE: char = '\u{e036}';
    pub const SIGN_OUT: char = '\u{e42a}';
    pub const BROOM: char = '\u{ec54}';
    pub const AIRPLANE: char = '\u{e002}';
    pub const COFFEE: char = '\u{e1c2}';
    pub const BELL_SLASH: char = '\u{e0d4}';
    pub const CIRCLE_HALF: char = '\u{e18c}';
    pub const MOON_STARS: char = '\u{e58e}';
    pub const DEVICE_ROTATE: char = '\u{edf2}';
    pub const LIGHTNING: char = '\u{e2de}';
    pub const SPEAKER_HIFI: char = '\u{ea08}';
    pub const GAME_CONTROLLER: char = '\u{e26e}';
}

pub fn font_for(weight: IconWeight) -> u8 {
    match weight {
        IconWeight::Bold => BOLD,
        IconWeight::Fill => FILL,
    }
}

/// Load Fill, Bold and Regular. Returns false when a face is missing, in
/// which case the callers draw nothing instead of half an icon set.
pub fn load(engine: &mut TextEngine) -> bool {
    let fill = engine
        .load_font_static(FILL, "Phosphor Fill", FILL_TTF)
        .is_ok();
    let bold = engine
        .load_font_static(BOLD, "Phosphor Bold", BOLD_TTF)
        .is_ok();
    let regular = engine
        .load_font_static(REGULAR, "Phosphor", REGULAR_TTF)
        .is_ok();
    // Optional: without them the Material style falls back to Phosphor.
    let _ = engine.load_font_static(MAT_OUTLINE, "Material Symbols Rounded", MAT_OUTLINE_TTF);
    let _ = engine.load_font_static(MAT_FILL, "Material Symbols Rounded Fill", MAT_FILL_TTF);
    let _ = engine.load_font_static(ANDROID, "LeafyAndroid", ANDROID_TTF);
    fill && bold && regular
}

/// Draw one glyph, centred, as large as fits in `area` with its ink box.
pub fn draw(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    weight: IconWeight,
    color: Color,
) {
    let weight = weight_of(ch, weight);
    let (m, font) = resolve(ch, font_for(weight), weight == IconWeight::Fill);
    if draw_ink(scene, text, area, m, font, color).is_none() && font != font_for(weight) {
        // Material face missing: keep the Phosphor icon.
        let _ = draw_ink(scene, text, area, ch, font_for(weight), color);
    }
}

/// `draw`, but only the part inside `clip`.
pub fn draw_part(scene: &mut Scene, text: &mut TextEngine, area: Rect, ch: char, weight: IconWeight, color: Color, clip: Rect) {
    let weight = weight_of(ch, weight);
    let (m, font) = resolve(ch, font_for(weight), weight == IconWeight::Fill);
    if draw_ink_in(scene, text, area, m, font, color, clip).is_none() && font != font_for(weight) {
        let _ = draw_ink_in(scene, text, area, ch, font_for(weight), color, clip);
    }
}

/// The weight to use for glyphs whose Fill form is a different shape, not just
/// a heavier one: in Phosphor Fill the close "X" is a solid square with a cross
/// cut out of it and the right caret is a solid triangle (it reads as "play").
/// Those use Bold when the user picked Fill, so they stay a cross and a chevron.
/// The magnifier is one of them everywhere: filled in it is a blob.
fn weight_of(ch: char, weight: IconWeight) -> IconWeight {
    if ch == glyph::MAGNIFYING_GLASS { stroke_weight(weight) } else { weight }
}

pub fn stroke_weight(weight: IconWeight) -> IconWeight {
    match weight {
        IconWeight::Fill => IconWeight::Bold,
        other => other,
    }
}

/// Draw one glyph as an outline (the Regular face). For toggles whose "off"
/// state is the outline of the "on" glyph, e.g. a heart.
pub fn draw_outline(scene: &mut Scene, text: &mut TextEngine, area: Rect, ch: char, color: Color) {
    let (m, font) = resolve(ch, REGULAR, false);
    if draw_ink(scene, text, area, m, font, color).is_none() && font != REGULAR {
        let _ = draw_ink(scene, text, area, ch, REGULAR, color);
    }
}

/// Draw the Material Symbols icon for a Phosphor glyph whatever the icon
/// style is (the Android status bar is always Material), Phosphor if the
/// Material face is missing.
pub fn draw_material(scene: &mut Scene, text: &mut TextEngine, area: Rect, ch: char, filled: bool, color: Color) {
    if ch == glyph::WIFI_SLASH && draw_ink(scene, text, area, NO_WIFI, ANDROID, color).is_some() {
        return;
    }
    let font = if filled { MAT_FILL } else { MAT_OUTLINE };
    let drawn = material(ch).and_then(|m| draw_ink(scene, text, area, m, font, color));
    if drawn.is_none() {
        let _ = draw_ink(scene, text, area, ch, if filled { FILL } else { BOLD }, color);
    }
}

/// Battery colour profile (AOSP `ColorProfile`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryColor {
    None,
    /// Charging: green.
    Active,
    /// Battery saver: yellow.
    Warning,
    /// Low battery: red.
    Error,
}

/// What the Android battery shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AndroidBattery {
    /// 0..1.
    pub level: f32,
    pub charging: bool,
    pub saver: bool,
    pub show_percent: bool,
}

impl AndroidBattery {
    /// AOSP: charging wins, then battery saver, then low (≤ 20 %).
    pub fn color(&self) -> BatteryColor {
        if self.charging {
            BatteryColor::Active
        } else if self.saver {
            BatteryColor::Warning
        } else if self.level <= 0.20 {
            BatteryColor::Error
        } else {
            BatteryColor::None
        }
    }
}

/// Android 17 battery (AOSP android17-release `BatteryFrame`: a solid
/// 24×13 body, radius 4, and a 1.5×6 cap one unit after it; drawn
/// 26.5×13). The empty part is the icon colour dimmed, the level fills it
/// from the left, the percentage sits inside in Google Sans Bold (dark on
/// the fill, light past it). Charging, a bolt (saver: a plus) stands in the
/// cap's place, over the end of the body, with a gap cut around it.
/// `fg` is the bar's icon colour; light `fg` = dark theme colours.
/// Its width in the frame's units: a mark sticks out further than the cap.
pub fn android_battery_units(charging: bool) -> f32 {
    if charging {
        30.4
    } else if saver() {
        30.8
    } else {
        26.5
    }
}

pub fn android_battery(scene: &mut Scene, text: &mut TextEngine, area: Rect, state: AndroidBattery, fg: Color) -> Rect {
    let wide = if state.charging { 30.4 } else if state.saver { 30.8 } else { 26.5 };
    let u = area.h.min(area.w * 13.0 / wide) / 13.0;
    let x0 = (area.x + (area.w - wide * u) * 0.5).round();
    let y0 = (area.y + (area.h - 13.0 * u) * 0.5).round();
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(x0 + x * u, y0 + y * u, w * u, h * u);
    let dark = (fg.r as u32 + fg.g as u32 + fg.b as u32) > 3 * 128;
    let hex = |v: u32| Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 255);
    // (the body with the gap, the mark) in LeafyAndroid, on the same grid.
    let mark = if state.charging { Some(('\u{e007}', '\u{e008}')) } else if state.saver { Some(('\u{e009}', '\u{e00a}')) } else { None };
    let fill = match state.color() {
        BatteryColor::None => fg,
        BatteryColor::Active => hex(0x18CC47),
        BatteryColor::Warning => hex(0xFFC917),
        BatteryColor::Error => hex(0xFF0E01),
    };
    // What reads on the fill: AOSP's black on its colours, else the bar's
    // background tone.
    let on_fill = if state.color() != BatteryColor::None {
        Color::rgba(0, 0, 0, 191)
    } else if dark { Color::rgba(18, 18, 22, 235) } else { Color::rgba(255, 255, 255, 245) };
    // Darker under a number, which is as light as the track is.
    let track = fg.with_alpha(fg.a as f32 / 255.0 * if state.show_percent { 0.2 } else { 0.38 });
    let level = state.level.clamp(0.0, 1.0);
    let body = r(0.0, 0.0, 24.0, 13.0);
    let part = |text: &mut TextEngine, ch: char, color: Color| {
        let mut quads = Vec::with_capacity(1);
        // 24 units per em, the grid's top at the ascent.
        text.layout(ch.encode_utf8(&mut [0u8; 4]), ANDROID, 24.0 * u, x0, y0 + 24.0 * u, color, &mut quads);
        quads
    };
    // 1. The body, dimmed: the empty part.
    if let Some((cut, sign)) = mark {
        let edge = x0 + if level >= 1.0 { 24.0 * u } else { (24.0 * level * u).round() };
        let quads = part(text, cut, track);
        push_sliced(scene, &quads, Rect::new(edge, body.y - 1.0, (body.right() + 1.0 - edge).max(0.0), body.h + 2.0));
        let quads = part(text, cut, fill);
        push_sliced(scene, &quads, Rect::new(body.x, body.y - 1.0, edge - body.x, body.h + 2.0));
        let quads = part(text, sign, fg);
        scene.push_text(&quads, None);
    } else {
        scene.push_solid(body, 4.0 * u, track);
    }
    // 2. The level from the left, cut by the body's round end.
    let fill_w = if level >= 1.0 { 24.0 } else { ((24.0 * level * u).round() / u).min(24.0) };
    let filled = r(0.0, 0.0, fill_w, 13.0);
    if fill_w > 0.0 && mark.is_none() {
        let end_r = (4.0 - (24.0 - fill_w)).clamp(0.0, 4.0) * u;
        let left = (4.0 * u).min(filled.w * 0.5);
        scene.push_solid_corners(filled, Corners { tl: left, bl: left, tr: end_r, br: end_r }, fill);
    }
    // 3. The cap, lit when full.
    let cap_c = if level >= 0.995 { fill } else { track };
    if mark.is_none() {
        scene.push_solid_corners(r(25.0, 3.5, 1.5, 6.0), Corners { tl: 0.0, bl: 0.0, tr: 0.75 * u, br: 0.75 * u }, cap_c);
    }
    // 4. The percent, two-toned at the fill's edge.
    let on = filled;
    let off = Rect::new(filled.right(), body.y, body.right() - filled.right(), body.h);
    let pct = format!("{:.0}", (level * 100.0).round());
    let text_at = |text: &mut TextEngine, scene: &mut Scene, canvas_x: f32, canvas_w: f32, size: f32| {
        let px = size * u;
        let w = text.measure(&pct, FONT_BOLD, px);
        let dx = (x0 + canvas_x * u + (canvas_w * u - w) * 0.5).round();
        let base = (y0 + (13.0 * u + px * 0.72) * 0.5).round();
        for (clip, color) in [(on, on_fill), (off, fg)] {
            if clip.w <= 0.0 {
                continue;
            }
            let mut quads = Vec::new();
            text.layout(&pct, FONT_BOLD, px, dx, base, color, &mut quads);
            push_sliced(scene, &quads, clip);
        }
    };
    if state.show_percent {
        // Beside a mark the number keeps clear of the gap.
        let (room, three) = (if mark.is_some() { 21.4 } else { 24.0 }, pct.len() >= 3);
        text_at(text, scene, 0.0, room, if three { 9.0 } else { 10.0 });
    }
    r(0.0, 0.0, wide, 13.0)
}

/// Wi-Fi signal levels 0..=4 from an RSSI in dBm (Android's classic
/// `calculateSignalLevel`: -100 dBm → 0, -55 dBm and better → 4).
pub fn wifi_level_from_rssi(rssi: i32) -> u8 {
    if rssi <= -100 {
        0
    } else if rssi >= -55 {
        4
    } else {
        ((rssi + 100) * 4 / 45).clamp(0, 4) as u8
    }
}

/// Android 17 status bar Wi-Fi (AOSP android17-release `ic_wifi_0..3`):
/// a dot and two arcs on a 16.21×12 grid, the parts above the level at
/// 45 % alpha. `level` is 0..=4 (`wifi_level_from_rssi`; 3 and 4 both
/// light everything); None = offline.
pub fn android_wifi(scene: &mut Scene, text: &mut TextEngine, area: Rect, level: Option<u8>, fg: Color) -> Rect {
    let u = area.h.min(area.w * 12.0 / 16.21) / 12.0;
    let x0 = (area.x + (area.w - 16.21 * u) * 0.5).round();
    let y0 = (area.y + (area.h - 12.0 * u) * 0.5).round();
    // The font is 1200 units per em with the grid's 12 units as its full
    // height above the baseline: px = 12 grid units.
    let px = 12.0 * u;
    let lit = level.map_or(0, |l| l.min(3));
    // Outer arc, inner arc, dot: lit from the dot up.
    for (i, ch) in ['\u{e000}', '\u{e001}', '\u{e002}'].into_iter().enumerate() {
        let on = level.is_some() && (3 - i as u8) <= lit;
        let color = if on { fg } else { fg.with_alpha(fg.a as f32 / 255.0 * 0.45) };
        let mut buf = [0u8; 4];
        let mut quads = Vec::with_capacity(1);
        text.layout(ch.encode_utf8(&mut buf), ANDROID, px, x0, y0 + px, color, &mut quads);
        scene.push_text(&quads, None);
    }
    Rect::new(x0, y0, 16.21 * u, 12.0 * u)
}

/// Battery parts, so the caller can put the number in the cavity.
pub struct BatteryGeometry {
    /// Drawn extent of the outline glyph.
    pub ink: Rect,
    /// Inner cavity where the fill and the digits live.
    pub cavity: Rect,
    /// Filled part of the cavity (grows from the left).
    pub fill: Rect,
}

/// Inner cavity of the 256px Phosphor artwork, as fractions of its ink box.
/// The ink box includes the terminal nub on the right, which is why these are
/// not symmetric: measured stroke bounds are x 24..208, y 72..184 inside an
/// ink box of x 7..256, y 56..200.
const CAVITY_X: (f32, f32) = (17.0 / 249.0, 201.0 / 249.0);
const CAVITY_Y: (f32, f32) = (16.0 / 144.0, 128.0 / 144.0);

/// Stroke width of the outline, as fractions of the ink box.
const STROKE_X: f32 = 17.0 / 249.0;
const STROKE_Y: f32 = 16.0 / 144.0;

/// How far the fill reaches into the stroke. The outline is drawn on top, so
/// the fill blends with the border instead of leaving a visible gap.
const FILL_OVERLAP: f32 = 0.5;

/// Battery: Regular empty-battery outline with a fill inside that tracks the
/// exact level (Android 14+), instead of five stepped variants.
pub fn battery(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    level: f32,
    outline: Color,
    fill: Color,
) -> BatteryGeometry {
    let ink = glyph_box(text, area, glyph::BATTERY_EMPTY, REGULAR)
        .map(|(ink, ..)| ink)
        .unwrap_or(area);
    let grow_x = ink.w * STROKE_X * FILL_OVERLAP;
    let grow_y = ink.h * STROKE_Y * FILL_OVERLAP;
    let cavity = Rect::new(
        ink.x + ink.w * CAVITY_X.0 - grow_x,
        ink.y + ink.h * CAVITY_Y.0 - grow_y,
        ink.w * (CAVITY_X.1 - CAVITY_X.0) + grow_x * 2.0,
        ink.h * (CAVITY_Y.1 - CAVITY_Y.0) + grow_y * 2.0,
    );
    let w = cavity.w * level.clamp(0.0, 1.0);
    let filled = Rect::new(cavity.x, cavity.y, w, cavity.h);
    // Square corners, and under the outline so the stroke stays crisp on top.
    if w > 0.5 {
        scene.push_solid(filled, 0.0, fill);
    }
    let _ = draw_ink(scene, text, area, glyph::BATTERY_EMPTY, REGULAR, outline);
    BatteryGeometry {
        ink,
        cavity,
        fill: filled,
    }
}

/// Draw `label` centred in `area`, split vertically at `split`.
///
/// Text cannot be cut by a rectangle in this renderer, so the glyph quads are
/// cropped at the split instead: the part over the fill takes `over`, the rest
/// takes `under`. That is the Android battery look, where the number is
/// knocked out of the fill.
pub fn knockout_text(
    scene: &mut Scene,
    text: &mut TextEngine,
    label: &str,
    font: u8,
    area: Rect,
    split: f32,
    over: Color,
    under: Color,
) {
    if label.is_empty() || area.w <= 1.0 || area.h <= 1.0 {
        return;
    }
    // Fit to the drawn pixels, not to line metrics: a probe layout gives the
    // exact ink box the digits will occupy.
    let mut probe = Vec::new();
    text.layout(label, font, area.h, 0.0, 0.0, under, &mut probe);
    let Some(ink) = quad_bounds(&probe) else {
        return;
    };
    let scale = (area.w * 0.88 / ink.w.max(0.01))
        .min(area.h * 0.8 / ink.h.max(0.01))
        .min(1.0);
    let px = area.h * scale;
    let mut quads = Vec::new();
    text.layout(label, font, px, 0.0, 0.0, under, &mut quads);
    let Some(ink) = quad_bounds(&quads) else {
        return;
    };
    // Whole pixels: the glyph quads are on the pixel grid, keep them there.
    let dx = (area.x + (area.w - ink.w) * 0.5 - ink.x).round();
    let dy = (area.y + (area.h - ink.h) * 0.5 - ink.y).round();
    for q in &mut quads {
        q.x += dx;
        q.y += dy;
    }
    let inside = crop_quads(&quads, area.x, split.min(area.right()), over);
    let outside = crop_quads(&quads, split.max(area.x), area.right(), under);
    scene.push_text(&inside, Some(area));
    scene.push_text(&outside, Some(area));
}

/// Bounding box of a laid-out run.
fn quad_bounds(quads: &[leafy_render::TextQuad]) -> Option<Rect> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for q in quads {
        min_x = min_x.min(q.x);
        min_y = min_y.min(q.y);
        max_x = max_x.max(q.x + q.w);
        max_y = max_y.max(q.y + q.h);
    }
    (max_x > min_x && max_y > min_y).then(|| Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

/// Keep only the part of every quad between `x0` and `x1`, with the UVs
/// adjusted so the glyph pixels stay put.
fn crop_quads(
    quads: &[leafy_render::TextQuad],
    x0: f32,
    x1: f32,
    color: Color,
) -> Vec<leafy_render::TextQuad> {
    let mut out = Vec::with_capacity(quads.len());
    for q in quads {
        if q.w <= 0.0 {
            continue;
        }
        let left = q.x.max(x0);
        let right = (q.x + q.w).min(x1);
        if right - left <= 0.01 {
            continue;
        }
        let t0 = (left - q.x) / q.w;
        let t1 = (right - q.x) / q.w;
        let u0 = q.uv[0] + (q.uv[2] - q.uv[0]) * t0;
        let u1 = q.uv[0] + (q.uv[2] - q.uv[0]) * t1;
        out.push(leafy_render::TextQuad {
            x: left,
            y: q.y,
            w: right - left,
            h: q.h,
            uv: [u0, q.uv[1], u1, q.uv[3]],
            color,
        });
    }
    out
}

/// Rasterise and place one glyph, then return its ink box on screen.
fn draw_ink(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    font: u8,
    color: Color,
) -> Option<Rect> {
    draw_ink_in(scene, text, area, ch, font, color, area)
}

/// `draw_ink`, showing only what falls inside `clip`.
fn draw_ink_in(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    font: u8,
    color: Color,
    clip: Rect,
) -> Option<Rect> {
    let (ink, px, xmin, ymin) = glyph_box(text, area, ch, font)?;
    let baseline = ink.y + ymin as f32 + ink.h;
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    let mut quads = Vec::with_capacity(1);
    text.layout(
        s,
        font,
        px,
        ink.x - xmin as f32,
        baseline,
        color,
        &mut quads,
    );
    push_sliced(scene, &quads, clip);
    Some(ink)
}

/// Glyphs cut to `clip`'s columns (the scene does not clip text itself, so
/// a two-toned number is two sliced copies).
fn push_sliced(scene: &mut Scene, quads: &[leafy_render::TextQuad], clip: Rect) {
    let cut: Vec<_> = quads.iter().filter_map(|q| q.slice(clip.x, clip.right())).collect();
    scene.push_text(&cut, Some(clip));
}

/// Where one glyph lands in `area`, plus the pixel size and the ink offsets
/// needed to lay it out.
fn glyph_box(
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    font: u8,
) -> Option<(Rect, f32, i32, i32)> {
    if area.w <= 0.0 || area.h <= 0.0 {
        return None;
    }
    let (pw, ph, _, _, _) = text.glyph_metrics(font, ch, area.h)?;
    if pw == 0 || ph == 0 {
        return None;
    }
    let fit = (area.w / pw as f32).min(area.h / ph as f32);
    let px = area.h * fit;
    let (w, h, xmin, ymin, _) = text.glyph_metrics(font, ch, px)?;
    let (w, h) = (w as f32, h as f32);
    let left = area.x + (area.w - w) * 0.5;
    let top = area.y + (area.h - h) * 0.5;
    Some((Rect::new(left, top, w, h), px, xmin, ymin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_button_glyphs_are_in_the_bold_face() {
        let mut text = TextEngine::new(512);
        assert!(load(&mut text));
        use leafy_apps::icon;
        for ch in [
            icon::X, icon::CARET_LEFT, icon::CARET_RIGHT, icon::CARET_UP, icon::ARROW_UP, icon::HOUSE, icon::DESKTOP,
            icon::FILE, icon::FILE_TEXT, icon::FILE_IMAGE, icon::FILE_AUDIO, icon::FILE_VIDEO, icon::FILE_CODE,
            icon::FILE_PDF, icon::FILE_ZIP, icon::DOWNLOAD, icon::IMAGE, icon::MUSIC_NOTES, icon::FILM_STRIP,
            icon::TRASH, icon::FOLDER, icon::FOLDER_PLUS, icon::MAGNIFYING_GLASS, icon::EYE, icon::EYE_SLASH,
            icon::LIST, icon::SQUARES_FOUR, icon::ARROWS_DOWN_UP, icon::COPY, icon::SCISSORS, icon::CLIPBOARD,
            icon::PENCIL,
        ] {
            let m = text.glyph_metrics(BOLD, ch, 24.0).expect("face loaded");
            assert!(m.0 > 4 && m.1 > 4, "{ch:?} has no ink: {m:?}");
        }
    }

    #[test]
    fn every_codepoint_exists_in_all_weights() {
        let mut text = TextEngine::new(512);
        assert!(load(&mut text), "embedded Phosphor fonts must load");
        let chars = [
            glyph::BATTERY_EMPTY,
            glyph::BELL,
            glyph::POWER,
            glyph::WIFI_HIGH,
            glyph::WIFI_SLASH,
            glyph::SPEAKER_SLASH,
            glyph::SPEAKER_LOW,
            glyph::SPEAKER_HIGH,
            glyph::CARET_DOWN,
            glyph::MAGNIFYING_GLASS,
            glyph::GEAR,
            glyph::SPARKLE,
            glyph::TERMINAL,
            glyph::FOLDER,
            glyph::GLOBE,
            glyph::SQUARES,
            glyph::PLAY,
            glyph::PAUSE,
            glyph::SKIP_FORWARD,
            glyph::SKIP_BACK,
            glyph::MUSIC_NOTES,
            glyph::X,
            glyph::HEART,
            glyph::SHUFFLE,
            glyph::REPEAT,
            glyph::VINYL_RECORD,
            glyph::MICROPHONE_STAGE,
            glyph::ARROW_LEFT,
            glyph::CARET_RIGHT,
            glyph::WAVEFORM,
            glyph::BROOM,
            glyph::AIRPLANE,
            glyph::COFFEE,
            glyph::BELL_SLASH,
            glyph::CIRCLE_HALF,
            glyph::MOON_STARS,
            glyph::DEVICE_ROTATE,
            glyph::LIGHTNING,
            glyph::SPEAKER_HIFI,
        ];
        for font in [FILL, BOLD, REGULAR] {
            for ch in chars {
                let (w, h, ..) = text
                    .glyph_metrics(font, ch, 24.0)
                    .unwrap_or_else(|| panic!("{ch:?} missing in font {font}"));
                assert!(w > 0 && h > 0, "{ch:?} has an empty bitmap in font {font}");
            }
        }
    }

    /// Every Phosphor codepoint declared in `glyph`, read from this file so a
    /// new glyph cannot be added without a Material counterpart.
    fn all_phosphor_glyphs() -> Vec<(String, char)> {
        let src = include_str!("iconfont.rs");
        let start = src.find("pub mod glyph {").unwrap();
        let end = start + src[start..].find("\n}").unwrap();
        src[start..end]
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix("pub const ")?;
                let (name, rest) = rest.split_once(": char = '\\u{")?;
                let hex = rest.split('}').next()?;
                Some((name.to_string(), char::from_u32(u32::from_str_radix(hex, 16).ok()?)?))
            })
            .collect()
    }

    #[test]
    fn every_glyph_has_a_material_icon_in_both_fills() {
        let mut text = TextEngine::new(512);
        load(&mut text);
        let glyphs = all_phosphor_glyphs();
        assert!(glyphs.len() >= 50, "parsed only {} glyphs", glyphs.len());
        // (The subset has no trophy: Phosphor's outline stands in.)
        for (name, ch) in glyphs.into_iter().filter(|g| g.1 != glyph::TROPHY) {
            let m = material(ch).unwrap_or_else(|| panic!("{name} has no Material icon"));
            for font in [MAT_OUTLINE, MAT_FILL] {
                let (w, h, ..) = text
                    .glyph_metrics(font, m, 24.0)
                    .unwrap_or_else(|| panic!("{name} ({m:?}) missing in Material font {font}"));
                assert!(w > 0 && h > 0, "{name} is empty in Material font {font}");
            }
        }
    }

    #[test]
    fn android_only_material_icons_are_in_both_fills() {
        let mut text = TextEngine::new(512);
        load(&mut text);
        for cp in mat::ALL {
            for font in [MAT_OUTLINE, MAT_FILL] {
                let (w, h, ..) = text.glyph_metrics(font, cp, 24.0).unwrap_or_else(|| panic!("{cp:?} missing in {font}"));
                assert!(w > 0 && h > 0);
            }
        }
    }

    #[test]
    fn the_android_wifi_parts_share_one_grid() {
        let mut text = TextEngine::new(512);
        load(&mut text);
        for ch in ['\u{e000}', '\u{e001}', '\u{e002}'] {
            let (w, h, ..) = text.glyph_metrics(ANDROID, ch, 24.0).expect("wifi glyph");
            assert!(w > 0 && h > 0);
        }
        // Outer arc is the widest, the dot the narrowest.
        let outer = text.glyph_metrics(ANDROID, '\u{e000}', 24.0).unwrap().0;
        let dot = text.glyph_metrics(ANDROID, '\u{e002}', 24.0).unwrap().0;
        assert!(outer > dot * 4, "outer {outer} vs dot {dot}");
    }

    #[test]
    fn wifi_levels_follow_android() {
        assert_eq!(wifi_level_from_rssi(-40), 4);
        assert_eq!(wifi_level_from_rssi(-55), 4);
        assert_eq!(wifi_level_from_rssi(-67), 2);
        assert_eq!(wifi_level_from_rssi(-80), 1);
        assert_eq!(wifi_level_from_rssi(-99), 0);
        assert_eq!(wifi_level_from_rssi(-120), 0);
    }

    #[test]
    fn the_battery_colour_follows_aosp_priority() {
        let b = |level: f32, charging: bool, saver: bool| AndroidBattery { level, charging, saver, show_percent: true };
        assert_eq!(b(0.5, false, false).color(), BatteryColor::None);
        assert_eq!(b(0.15, false, false).color(), BatteryColor::Error);
        assert_eq!(b(0.15, false, true).color(), BatteryColor::Warning);
        assert_eq!(b(0.15, true, true).color(), BatteryColor::Active);
    }

    #[test]
    fn the_android_battery_fills_from_the_left_inside_its_frame() {
        let mut text = TextEngine::new(512);
        load(&mut text);
        let mut scene = Scene::new();
        // 2 px per grid unit: the 26.5×13 Android 17 frame.
        let area = Rect::new(10.0, 10.0, 53.0, 26.0);
        let fg = Color::rgba(255, 255, 255, 255);
        let state = AndroidBattery { level: 0.5, charging: false, saver: false, show_percent: false };
        let frame = android_battery(&mut scene, &mut text, area, state, fg);
        assert_eq!(frame, area);
        let fill = scene
            .cmds
            .iter()
            .find_map(|c| match c {
                leafy_render::scene::Cmd::Solid(s) if s.color == fg => Some(s.rect),
                _ => None,
            })
            .expect("level fill");
        // Half of the 24-unit body, from its left end.
        assert!((fill.x - 10.0).abs() < 0.01, "{fill:?}");
        assert!((fill.w - 24.0).abs() < 0.01, "{fill:?}");
        assert!((fill.h - 26.0).abs() < 0.01, "{fill:?}");
        // Charging: the bolt sticks out past the body, where the cap was.
        let area = Rect::new(10.0, 10.0, 60.8, 26.0);
        let mut scene = Scene::new();
        assert_eq!(android_battery(&mut scene, &mut text, area, AndroidBattery { charging: true, ..state }, fg), area);
        let right = scene.cmds.iter().filter_map(|c| match c { leafy_render::scene::Cmd::Text(t) => Some(t.rect.right()), _ => None }).reduce(f32::max).unwrap();
        assert!((68.0..=72.0).contains(&right), "{right}");
    }
}

