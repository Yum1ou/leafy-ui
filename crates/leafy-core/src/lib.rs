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

pub mod addons;
pub mod appset;
pub mod audio;
pub mod automation;
pub mod autostart;
pub mod hct;
pub mod bezier;
pub mod clock;
pub mod color;
pub mod config;
pub mod dbus;
pub mod fsio;
pub mod glass;
pub mod i18n;
pub mod ipc;
pub mod json;
pub mod keys;
pub mod layout;
pub mod login;
pub mod media;
pub mod mem;
pub mod modules;
pub mod mpv;
pub mod output;
pub mod palettes;
pub mod pkgs;
pub mod proc;
pub mod snap;
pub mod sounds;
pub mod spring;
pub mod state;
pub mod theme;
pub mod time;
pub mod extras;
pub mod fetch;
pub mod pride;
pub mod ultra;
pub mod wallfx;
pub mod dacq;
pub mod fx;
pub mod saver;
pub mod services;
pub mod update;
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

    /// A folder of the user's (`"PICTURES"`, `"DOWNLOAD"`…) as set in
    /// `user-dirs.dirs` (`Obrazy` on a Polish system), else `~/fallback`.
    pub fn user_dir(key: &str, fallback: &str) -> PathBuf {
        let home = home();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        user_dir_in(&text, key, &home).unwrap_or_else(|| home.join(fallback))
    }

    pub(crate) fn user_dir_in(text: &str, key: &str, home: &std::path::Path) -> Option<PathBuf> {
        let start = format!("XDG_{key}_DIR=");
        let value = text.lines().find_map(|l| l.trim().strip_prefix(&start))?;
        let path = PathBuf::from(value.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy()));
        // "$HOME/" means the folder is switched off.
        (path.is_absolute() && path != home).then_some(path)
    }

    /// What the apps keep for good (game scores, projects): not a cache.
    pub fn data_dir() -> PathBuf {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("leafyui")
    }

    pub fn home() -> PathBuf {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"))
    }
}

#[cfg(test)]
mod user_dir_tests {
    #[test]
    fn user_dirs_are_read_and_switched_off_ones_skipped() {
        let home = std::path::Path::new("/home/x");
        let text = "# c\nXDG_PICTURES_DIR=\"$HOME/Obrazy\"\nXDG_MUSIC_DIR=\"/mnt/m\"\nXDG_DESKTOP_DIR=\"$HOME/\"\n";
        let at = |k| super::paths::user_dir_in(text, k, home);
        assert_eq!(at("PICTURES"), Some("/home/x/Obrazy".into()));
        assert_eq!(at("MUSIC"), Some("/mnt/m".into()));
        assert_eq!(at("DESKTOP"), None);
        assert_eq!(at("VIDEOS"), None);
    }
}
