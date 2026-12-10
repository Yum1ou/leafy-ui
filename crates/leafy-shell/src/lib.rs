//! `leafy-shell` — the desktop shell model and drawing.
//!
//! The shell is a library, not a daemon: the compositor owns the event loop,
//! calls `tick`, lays out bars per output and replays the produced `Scene`.
//! That keeps the whole desktop in one process with no IPC hop and no second
//! event loop.

pub mod alttab;
pub mod apps;
pub mod cc;
pub mod decor;
pub mod datetime;
pub mod fonts;
pub mod iconcache;
pub mod icons;
pub mod lock;
pub mod music;
pub mod pass_shapes;
pub mod power;
pub mod tablet;
pub mod search;
pub mod shell;
pub mod settings;
pub mod sources;
pub mod widgets;

pub use leafy_render::Color;
pub use shell::{Action, BarView, Hit, HitAction, Key, Notification, Osd, Shell};
