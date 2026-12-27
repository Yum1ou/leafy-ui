//! Session-level helpers: config bootstrap and action execution.
//!
//! Kept apart from the Wayland plumbing so both future backends (nested and
//! DRM) share identical behaviour when a launcher entry is clicked or
//! `leafyctl` asks for a spawn.

use leafy_core::config::Config;
use leafy_core::paths;
use leafy_shell::Action;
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

/// The shared `playerctl` watcher (`leafy_core::media::Watcher`), plus
/// collecting finished child processes about once a second.
pub struct MediaWatcher {
    watch: leafy_core::media::Watcher,
    last_reap: Instant,
}

impl Default for MediaWatcher {
    fn default() -> Self {
        Self { watch: leafy_core::media::Watcher::new(), last_reap: Instant::now() }
    }
}

impl MediaWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply the newest result (cheap: one mutex lock, no I/O).
    pub fn poll(&mut self, shell: &mut leafy_shell::Shell) {
        if self.last_reap.elapsed() >= Duration::from_secs(1) {
            self.last_reap = Instant::now();
            leafy_core::proc::reap_finished();
        }
        if let Some(p) = shell.choose_player.take() {
            self.watch.choose(&p);
        }
        self.watch.poll(&mut shell.media);
        if shell.players != self.watch.players() {
            shell.players = self.watch.players().to_vec();
        }
    }
}

/// Keyboard layout as xkbcommon wants it. An empty field means "library
/// default" — which also honours `XKB_DEFAULT_*` from the environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XkbSettings {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: Option<String>,
}

impl XkbSettings {
    pub fn config(&self) -> smithay::input::keyboard::XkbConfig<'_> {
        smithay::input::keyboard::XkbConfig {
            rules: &self.rules,
            model: &self.model,
            layout: &self.layout,
            variant: &self.variant,
            options: self.options.clone(),
        }
    }

    /// The layout the system is configured with, so a Polish keyboard types
    /// Polish letters without the user setting anything for LeafyUI.
    ///
    /// Order: `LEAFY_XKB_*` → `XKB_DEFAULT_*` (left to libxkbcommon) →
    /// `/etc/default/keyboard` → X11 `xorg.conf.d` snippets (what
    /// `localectl set-x11-keymap` writes) → `/etc/vconsole.conf`.
    pub fn detect() -> Self {
        Self::detect_with(
            &|key| std::env::var(key).ok().filter(|v| !v.trim().is_empty()),
            &|path| std::fs::read_to_string(path).ok(),
            &|dir| {
                let mut files: Vec<String> = std::fs::read_dir(dir)
                    .map(|entries| {
                        entries
                            .filter_map(|e| e.ok())
                            .map(|e| e.path().to_string_lossy().into_owned())
                            .filter(|p| p.ends_with(".conf"))
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort();
                files
            },
        )
    }

    fn detect_with(
        env: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&str) -> Option<String>,
        list: &dyn Fn(&str) -> Vec<String>,
    ) -> Self {
        if let Some(layout) = env("LEAFY_XKB_LAYOUT") {
            return Self {
                rules: String::new(),
                model: env("LEAFY_XKB_MODEL").unwrap_or_default(),
                layout,
                variant: env("LEAFY_XKB_VARIANT").unwrap_or_default(),
                options: env("LEAFY_XKB_OPTIONS"),
            };
        }
        if env("XKB_DEFAULT_LAYOUT").is_some() {
            return Self::default();
        }
        if let Some(found) = read("/etc/default/keyboard").and_then(|t| Self::from_default_keyboard(&t)) {
            return found;
        }
        for path in list("/etc/X11/xorg.conf.d") {
            if let Some(found) = read(&path).and_then(|t| Self::from_xorg_conf(&t)) {
                return found;
            }
        }
        if let Some(layout) = read("/etc/vconsole.conf").and_then(|t| layout_from_vconsole(&t)) {
            return Self { layout, ..Self::default() };
        }
        Self::default()
    }

    /// `/etc/default/keyboard`: `XKBLAYOUT="pl"`, `XKBVARIANT=""`, …
    pub fn from_default_keyboard(text: &str) -> Option<Self> {
        let value = |key: &str| -> Option<String> {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.starts_with('#'))
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let layout = value("XKBLAYOUT")?;
        Some(Self {
            rules: String::new(),
            model: value("XKBMODEL").unwrap_or_default(),
            layout,
            variant: value("XKBVARIANT").unwrap_or_default(),
            options: value("XKBOPTIONS"),
        })
    }

    /// An X11 `InputClass` snippet: `Option "XkbLayout" "pl"`, …
    pub fn from_xorg_conf(text: &str) -> Option<Self> {
        let value = |key: &str| -> Option<String> {
            text.lines().map(str::trim).filter(|l| !l.starts_with('#')).find_map(|l| {
                let rest = l.strip_prefix("Option")?.trim_start();
                let mut parts = rest.split('"').filter(|p| !p.trim().is_empty());
                let name = parts.next()?;
                let val = parts.next()?;
                (name == key).then(|| val.trim().to_string()).filter(|v| !v.is_empty())
            })
        };
        let layout = value("XkbLayout")?;
        Some(Self {
            rules: String::new(),
            model: value("XkbModel").unwrap_or_default(),
            layout,
            variant: value("XkbVariant").unwrap_or_default(),
            options: value("XkbOptions"),
        })
    }
}

/// `KEYMAP=pl2` → `pl`. Only the plain two-letter case is trusted; anything
/// stranger keeps the library default instead of guessing wrongly.
fn layout_from_vconsole(text: &str) -> Option<String> {
    let keymap = text
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("KEYMAP="))?
        .trim()
        .trim_matches('"');
    let prefix: String = keymap.chars().take_while(|c| c.is_ascii_lowercase()).take(2).collect();
    if prefix.len() != 2 {
        return None;
    }
    let rest = &keymap[2..];
    if !(rest.is_empty() || rest.starts_with('-') || rest.starts_with(|c: char| c.is_ascii_digit())) {
        return None;
    }
    Some(if prefix == "uk" { "gb".into() } else { prefix })
}

pub fn save_config(config: &Config) {
    let path = paths::config_file();
    if let Err(err) = config.save(&path) {
        eprintln!("leafyui: cannot save config: {err}");
    }
}

static HARDWARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Not a window inside another session.
pub fn on_hardware() {
    HARDWARE.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_hardware() -> bool {
    HARDWARE.load(std::sync::atomic::Ordering::Relaxed) && !leafy_core::login::on()
}

/// Tell the services that D-Bus (and systemd, where there is one) start by
/// themselves where this session is: without it the file windows of the
/// portal have no display to open on. `more` = extra `NAME=value`.
pub fn announce(more: &[String]) {
    let mut cmd = std::process::Command::new("dbus-update-activation-environment");
    if std::path::Path::new("/run/systemd/system").is_dir() {
        cmd.arg("--systemd");
    }
    cmd.args(["WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"]).args(more);
    // A thread to wait for it, so that it leaves no zombie.
    std::thread::spawn(move || match cmd.stdout(std::process::Stdio::null()).status() {
        Ok(s) if s.success() => {}
        other => eprintln!("leafyui: the session services do not know our display: {other:?}"),
    });
}

/// All that the login screen may do: end when somebody is in, sleep,
/// restart, power off.
fn login_allows(action: &Action) -> bool {
    match action {
        Action::Quit => true,
        Action::Spawn(command) if leafy_shell::lock::POWER_ROWS.iter().any(|p| p.command() == command) => {
            let real = HARDWARE.load(std::sync::atomic::Ordering::Relaxed);
            if !real {
                eprintln!("leafyui: login: would run `{command}`");
            }
            real
        }
        _ => false,
    }
}

/// Run a shell action. Returns `false` when the compositor should exit.
pub fn execute(action: Action, shell: &mut leafy_shell::Shell) -> bool {
    if leafy_core::login::on() && !login_allows(&action) {
        return true;
    }
    match action {
        // A built-in app (`apps::BUILTINS`): a request to the shell itself.
        Action::Spawn(command) if command.starts_with("leafy:") => {
            match leafy_core::ipc::Request::parse(&command["leafy:".len()..]) {
                Ok(request) => match shell.handle(&request).1 {
                    Some(action) => execute(action, shell),
                    None => true,
                },
                Err(err) => {
                    eprintln!("leafyui: `{command}`: {err}");
                    true
                }
            }
        }
        Action::Spawn(command) => {
            // The child outlives the click handler; `reap_finished` (called
            // once a second from the media poll) collects its exit status so
            // launched apps and volume steps never pile up as zombies.
            // kitty gets the theme's config (`themesync`).
            // The buttons are for the player shown, not whichever is first.
            let command = match command.strip_prefix("playerctl ") {
                Some(rest) if !shell.media.player.is_empty() && !rest.starts_with('-') && shell.media.player.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) => format!("playerctl -p {} {rest}", shell.media.player),
                _ => command,
            };
            let command = leafy_shell::themesync::wrap_command(&command, shell.themesync.conf().as_deref());
            let command = leafy_browser::dress(&command, &shell.theme, &shell.config.browser, shell.config.theme.smoothing);
            if let Err(err) = leafy_core::proc::spawn_detached(&command) {
                eprintln!("leafyui: spawn `{command}` failed: {err}");
            }
            true
        }
        Action::Thaw => {
            leafy_shell::freeze::thaw();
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
        // The backends press the key in the focused client themselves.
        Action::Back | Action::DragFiles(_) | Action::Dropped(_) | Action::OskText(_) | Action::OskKey(_) | Action::Insert(_) | Action::Paste => true,
        // Routed to the notification daemon by `App::handle_action`.
        Action::NotificationClosed { .. } | Action::NotificationAction { .. } | Action::Screenshot { .. } | Action::PickColor { .. } | Action::Macro(_) | Action::Freeze(_) => true,
        Action::ToggleLauncher | Action::CloseLauncher => true,
        // Backends send the xdg_toplevel.close request themselves (they own
        // the surface list); here it is a no-op so the session stays alive.
        Action::CloseFocused => true,
        // Windows that have a client are closed through the protocol by the
        // compositor before this is reached; what arrives here has no client
        // (it only exists in the shell's window model), so drop it directly.
        Action::CloseWindow(id) => {
            shell.wm.close_window(id);
            true
        }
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

    fn no_env(_: &str) -> Option<String> {
        None
    }
    fn no_files(_: &str) -> Option<String> {
        None
    }
    fn no_dir(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn debian_keyboard_file_gives_the_layout() {
        let text = "# KEYBOARD CONFIGURATION FILE\nXKBMODEL=\"pc105\"\nXKBLAYOUT=\"pl\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"grp:alt_shift_toggle,caps:escape\"\nBACKSPACE=\"guess\"\n";
        let k = XkbSettings::from_default_keyboard(text).unwrap();
        assert_eq!(k.layout, "pl");
        assert_eq!(k.model, "pc105");
        assert_eq!(k.variant, "");
        assert_eq!(k.options.as_deref(), Some("grp:alt_shift_toggle,caps:escape"));
        assert_eq!(XkbSettings::from_default_keyboard("XKBMODEL=pc105\n"), None, "no layout, nothing to apply");
        assert_eq!(XkbSettings::from_default_keyboard("#XKBLAYOUT=\"de\"\n"), None, "comments are ignored");
    }

    #[test]
    fn xorg_snippet_from_localectl_gives_the_layout() {
        let text = "# Written by systemd-localed(8)\nSection \"InputClass\"\n        Identifier \"system-keyboard\"\n        MatchIsKeyboard \"on\"\n        Option \"XkbLayout\" \"pl,us\"\n        Option \"XkbModel\" \"pc105\"\n        Option \"XkbVariant\" \",intl\"\n        Option \"XkbOptions\" \"grp:win_space_toggle\"\nEndSection\n";
        let k = XkbSettings::from_xorg_conf(text).unwrap();
        assert_eq!(k.layout, "pl,us");
        assert_eq!(k.variant, ",intl");
        assert_eq!(k.model, "pc105");
        assert_eq!(k.options.as_deref(), Some("grp:win_space_toggle"));
        assert_eq!(XkbSettings::from_xorg_conf("Section \"Device\"\nEndSection\n"), None);
    }

    #[test]
    fn vconsole_keymap_is_only_trusted_when_it_is_plain() {
        assert_eq!(layout_from_vconsole("KEYMAP=pl\n").as_deref(), Some("pl"));
        assert_eq!(layout_from_vconsole("KEYMAP=pl2\n").as_deref(), Some("pl"));
        assert_eq!(layout_from_vconsole("KEYMAP=de-latin1\n").as_deref(), Some("de"));
        assert_eq!(layout_from_vconsole("KEYMAP=uk\n").as_deref(), Some("gb"));
        assert_eq!(layout_from_vconsole("KEYMAP=dvorak\n"), None);
        assert_eq!(layout_from_vconsole("FONT=lat9w-16\n"), None);
    }

    #[test]
    fn keyboard_layout_sources_are_tried_in_order() {
        let leafy = |k: &str| (k == "LEAFY_XKB_LAYOUT").then(|| "de".to_string());
        let files = |p: &str| (p == "/etc/default/keyboard").then(|| "XKBLAYOUT=\"pl\"\n".to_string());
        // Explicit LeafyUI override beats the system.
        assert_eq!(XkbSettings::detect_with(&leafy, &files, &no_dir).layout, "de");
        // XKB_DEFAULT_* is left to libxkbcommon: nothing is forced.
        let xkb_env = |k: &str| (k == "XKB_DEFAULT_LAYOUT").then(|| "fr".to_string());
        assert_eq!(XkbSettings::detect_with(&xkb_env, &files, &no_dir), XkbSettings::default());
        // System files next.
        assert_eq!(XkbSettings::detect_with(&no_env, &files, &no_dir).layout, "pl");
        let xorg = |p: &str| (p == "/etc/X11/xorg.conf.d/00-keyboard.conf")
            .then(|| "Option \"XkbLayout\" \"cz\"\n".to_string());
        let dir = |d: &str| {
            if d == "/etc/X11/xorg.conf.d" { vec!["/etc/X11/xorg.conf.d/00-keyboard.conf".to_string()] } else { vec![] }
        };
        assert_eq!(XkbSettings::detect_with(&no_env, &xorg, &dir).layout, "cz");
        let vconsole = |p: &str| (p == "/etc/vconsole.conf").then(|| "KEYMAP=pl\n".to_string());
        assert_eq!(XkbSettings::detect_with(&no_env, &vconsole, &no_dir).layout, "pl");
        // Nothing configured: the library default.
        assert_eq!(XkbSettings::detect_with(&no_env, &no_files, &no_dir), XkbSettings::default());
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
