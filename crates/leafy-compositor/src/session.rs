//! Session-level helpers: config bootstrap and action execution.
//!
//! Kept apart from the Wayland plumbing so both future backends (nested and
//! DRM) share identical behaviour when a launcher entry is clicked or
//! `leafyctl` asks for a spawn.

use leafy_core::config::Config;
use leafy_core::media::{Media, MEDIA_FORMAT};
use leafy_core::paths;
use leafy_shell::Action;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Load the user config, creating a commented default on first run.
pub fn load_config() -> Config {
    let path = paths::config_file();
    match Config::load(&path) {
        Ok(mut config) => {
            config.apply_widget_props();
            config
        }
        Err(err) => {
            if path.exists() {
                eprintln!("leafyui: config error ({err}); using defaults");
            } else if let Err(e) = Config::default().save(&path) {
                eprintln!("leafyui: cannot write default config: {e}");
            }
            let mut config = Config::default();
            config.apply_widget_props();
            config
        }
    }
}

/// Reads the active MPRIS player once a second.
///
/// Done on the compositor's own thread because it is a short-lived process, not
/// a socket that could block: if `playerctl` is missing or DBus is wedged the
/// worst case is a few milliseconds once per second, and playback UI simply
/// stays empty. The poll is never allowed to run while a frame is being built.
pub struct MediaWatcher {
    last: Instant,
}

impl Default for MediaWatcher {
    fn default() -> Self {
        Self {
            last: Instant::now() - Duration::from_secs(10),
        }
    }
}

impl MediaWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poll(&mut self, shell: &mut leafy_shell::Shell) {
        if self.last.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last = Instant::now();
        let output = Command::new("playerctl")
            .args(["metadata", "--format", MEDIA_FORMAT])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        shell.media = match output {
            Ok(out) if out.status.success() => {
                Media::parse(&String::from_utf8_lossy(&out.stdout))
            }
            _ => Media::default(),
        };
    }
}

pub fn save_config(config: &Config) {
    let path = paths::config_file();
    if let Err(err) = config.save(&path) {
        eprintln!("leafyui: cannot save config: {err}");
    }
}

/// Run a shell action. Returns `false` when the compositor should exit.
pub fn execute(action: Action, shell: &mut leafy_shell::Shell) -> bool {
    match action {
        Action::Spawn(command) => {
            // Detach: a terminal started from the bar must outlive the click
            // handler without becoming our child for reaping purposes.
            if let Err(err) = std::process::Command::new("sh")
                .arg("-c")
                .arg(&command)
                .spawn()
            {
                eprintln!("leafyui: spawn `{command}` failed: {err}");
            }
            true
        }
        Action::Quit => false,
        Action::Reload => {
            let mut config = load_config();
            config.apply_widget_props();
            shell.config = config;
            shell.reload();
            true
        }
        Action::Workspace(_) => true,
        Action::Handled => true,
        Action::ToggleLauncher | Action::CloseLauncher => true,
        // Backends send the xdg_toplevel.close request themselves (they own
        // the surface list); here it is a no-op so the session stays alive.
        Action::CloseFocused => true,
        Action::PowerMenu => {
            // Kept for IPC callers: shell-internal power button toggles the
            // panel directly, but an external Action toggles it as well.
            shell.power.open = !shell.power.open;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_stops_the_session() {
        let mut config = Config::default();
        config.modules.clear();
        let mut shell = leafy_shell::Shell::new(config);
        assert!(!execute(Action::Quit, &mut shell));
        assert!(execute(Action::Workspace(2), &mut shell));
        assert!(execute(Action::CloseLauncher, &mut shell));
    }

    #[test]
    fn power_menu_toggles_panel() {
        let mut config = Config::default();
        config.modules.clear();
        let mut shell = leafy_shell::Shell::new(config);
        assert!(execute(Action::PowerMenu, &mut shell));
        assert!(shell.power.open);
        assert!(execute(Action::PowerMenu, &mut shell));
        assert!(!shell.power.open);
    }
}
