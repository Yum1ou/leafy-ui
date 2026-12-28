//! `leafy-shell` — the desktop shell model and drawing.
//!
//! The shell is a library, not a daemon: the compositor owns the event loop,
//! calls `tick`, lays out bars per output and replays the produced `Scene`.
//! That keeps the whole desktop in one process with no IPC hop and no second
//! event loop.


/// Glass material for a panel (thin wrapper over `Theme::panel_glass`).
pub fn panel_glass(theme: &leafy_core::theme::Theme, base: leafy_core::Color, opacity: f32) -> leafy_core::glass::Glass {
    theme.panel_glass(base, opacity)
}

pub mod addons;
pub mod alttab;
pub mod accent;
pub mod apps;
pub mod auto;
pub mod auth;
pub mod bared;
pub mod calendar;
pub mod cc;
pub mod decor;
pub mod display;
pub mod desk;
pub mod deskw;
pub mod dockdrag;
pub mod drawer;
pub mod clipboard;
pub mod emojipad;
pub mod emojiset;
pub mod home;
pub mod homefolders;
pub mod drawn;
pub mod homewidgets;
pub mod toys;
pub mod datetime;
pub mod fonts;
pub mod iconcache;
pub mod iconfont;
pub mod icons;
pub mod lock;
pub mod login;
pub mod lyrics;
pub mod morph;
pub mod tray;
pub mod mediapop;
pub mod music;
pub mod notify;
pub mod osd;
pub mod osk;
pub mod pass_shapes;
pub mod pop;
pub mod recents;
pub mod power;
pub mod console;
pub mod library;
pub mod freeze;
pub mod gamepad;
pub mod bubble;
pub mod split;
pub mod startmenu;
pub mod tablet;
pub mod taskbar;
pub mod themesync;
pub mod scroll;
pub mod search;
pub mod barfx;
pub mod covers;
pub mod dac;
pub mod segfx;
pub mod shell;
pub mod shot;
pub mod settings;
pub mod songart;
pub mod sources;
pub mod syspage;
pub mod sysstate;
pub mod walls;
pub mod widgets;

pub use leafy_render::Color;
pub use shell::{Action, BarView, Hit, HitAction, Key, Notification, Osd, Shell};

/// The glass rim alone on a card or tile inside a panel (Settings → Glass:
/// rim width), so the parts of a panel get the same edge as the panel
/// itself. Nothing when that slider is at 0.
pub fn rim(scene: &mut leafy_render::Scene, theme: &leafy_core::theme::Theme, rect: leafy_render::Rect, corners: leafy_render::Corners, fade: f32) {
    if let Some(g) = theme.rim(fade) {
        scene.push_glass_corners(rect, corners, g);
    }
}

/// A card or a button on glass: its fill and the rim.
pub fn pane(scene: &mut leafy_render::Scene, theme: &leafy_core::theme::Theme, rect: leafy_render::Rect, corners: leafy_render::Corners, fill: Color) {
    scene.push_solid_corners(rect, corners, fill);
    rim(scene, theme, rect, corners, fill.a as f32 / 255.0 * 2.0);
}
