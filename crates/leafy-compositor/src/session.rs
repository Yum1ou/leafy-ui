//! Session-level helpers: config bootstrap and action execution.
//!
//! Kept apart from the Wayland plumbing so both future backends (nested and
//! DRM) share identical behaviour when a launcher entry is clicked or
//! `leafyctl` asks for a spawn.

use leafy_core::config::Config;
use leafy_core::paths;
use leafy_shell::Action;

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
        Action::ToggleLauncher | Action::CloseLauncher => true,
        Action::PowerMenu => {
            shell.notify("Power", "Session menu is not wired yet");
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
    fn power_menu_notifies() {
        let mut config = Config::default();
        config.modules.clear();
        let mut shell = leafy_shell::Shell::new(config);
        assert!(execute(Action::PowerMenu, &mut shell));
        assert_eq!(shell.notifications.len(), 1);
    }
}
