//! `leafy-core` — everything LeafyUI needs that does not touch a GPU, a socket
//! or a device. Zero dependencies, zero allocation in hot paths, `no_std`-friendly
//! maths. Every other crate builds on this one.
//!
//! Design rules (see `docs/ARCHITECTURE.md`):
//! * no global state, no lazy statics holding buffers;
//! * every allocation is owned by a structure with an explicit `unload`;
//! * animations are analytic springs, so they cost O(1) per frame and are
//!   frame-rate independent;
//! * data that changes rarely (theme, layout) is computed once and borrowed.

pub mod bezier;
pub mod color;
pub mod config;
pub mod glass;
pub mod ipc;
pub mod json;
pub mod layout;
pub mod media;
pub mod modules;
pub mod output;
pub mod snap;
pub mod spring;
pub mod state;
pub mod theme;
pub mod time;
pub mod wallpaper;

pub use color::Color;
pub use spring::Spring;

/// Version string reported by the shell, the CLI and the compositor.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Directory layout used by every LeafyUI binary.
pub mod paths {
    use std::path::PathBuf;

    /// `$XDG_CONFIG_HOME/leafyui` (default `~/.config/leafyui`).
    pub fn config_dir() -> PathBuf {
        if let Some(p) = std::env::var_os("XDG_CONFIG_HOME") {
            if !p.is_empty() {
                return PathBuf::from(p).join("leafyui");
            }
        }
        home().join(".config/leafyui")
    }

    /// `$XDG_CACHE_HOME/leafyui` (default `~/.cache/leafyui`).
    pub fn cache_dir() -> PathBuf {
        if let Some(p) = std::env::var_os("XDG_CACHE_HOME") {
            if !p.is_empty() {
                return PathBuf::from(p).join("leafyui");
            }
        }
        home().join(".cache/leafyui")
    }

    /// Main configuration file.
    pub fn config_file() -> PathBuf {
        config_dir().join("leafy.conf")
    }

    /// Runtime directory used for the control socket.
    ///
    /// `$XDG_RUNTIME_DIR` is the only correct place (tmpfs, per-user, cleaned
    /// up by the session manager); the fallback keeps headless tests working.
    pub fn runtime_dir() -> PathBuf {
        if let Some(p) = std::env::var_os("XDG_RUNTIME_DIR") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        std::env::temp_dir()
    }

    pub fn control_socket() -> PathBuf {
        runtime_dir().join("leafyui.sock")
    }

    fn home() -> PathBuf {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"))
    }
}
