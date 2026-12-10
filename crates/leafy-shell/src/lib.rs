//! `leafy-shell` — the desktop shell model and drawing.
//!
//! The shell is a library, not a daemon: the compositor owns the event loop,
//! calls `tick`, lays out bars per output and replays the produced `Scene`.
//! That keeps the whole desktop in one process with no IPC hop and no second
//! event loop.

pub mod apps;
pub mod datetime;
pub mod fonts;
pub mod icons;
pub mod music;
pub mod shell;
pub mod settings;
pub mod sources;
pub mod widgets;

pub use leafy_render::Color;
pub use shell::{Action, BarView, Hit, HitAction, Key, Notification, Osd, Shell};
