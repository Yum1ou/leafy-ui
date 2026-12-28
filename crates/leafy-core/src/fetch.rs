//! The leaf in fastfetch, as Glitter's stars were: `[fetch]` says how it
//! looks, and a marked block in the shells' start files makes `fastfetch`
//! ours. The block only does anything inside a Leafy session.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct FetchConfig {
    /// One of [`LOGOS`].
    pub logo: String,
    /// One of [`STYLES`].
    pub style: String,
    /// Shown by itself in every new terminal.
    pub auto: bool,
}

pub const LOGOS: [(&str, &str); 3] = [("off", "System logo"), ("leaf", "Leaf"), ("anim", "Leaf in the wind")];
/// `classic` is the user's own fastfetch config.
pub const STYLES: [(&str, &str); 3] = [("classic", "Your own"), ("short", "Short"), ("icons", "With icons")];

impl Default for FetchConfig {
    fn default() -> Self {
        Self { logo: "off".into(), style: "classic".into(), auto: false }
    }
}

impl FetchConfig {
    pub fn read(s: &crate::config::Section) -> Self {
        let mut c = Self::default();
        let one_of = |list: &[(&str, &str)], key: &str, to: &mut String| {
            if let Some(v) = s.get(key).and_then(|v| v.as_str()).filter(|v| list.iter().any(|l| l.0 == v.trim())) {
                *to = v.trim().to_string();
            }
        };
        one_of(&LOGOS, "logo", &mut c.logo);
        one_of(&STYLES, "style", &mut c.style);
        if let Some(v) = s.get("auto").and_then(|v| v.as_bool()) {
            c.auto = v;
        }
        c
    }

    pub fn write(&self, s: &mut crate::config::Section) {
        use crate::config::Value;
        s.set("logo", Value::Str(self.logo.clone()));
        s.set("style", Value::Str(self.style.clone()));
        s.set("auto", Value::Bool(self.auto));
    }

    fn on(&self) -> bool {
        *self != Self::default()
    }
}

const FROM: &str = "# >>> leafy-fetch >>>";
const TO: &str = "# <<< leafy-fetch <<<";

/// `text` without our block. A block whose end is missing is left alone:
/// what follows it is the user's.
fn without(text: &str) -> String {
    let Some(a) = text.find(FROM) else { return text.to_string() };
    let Some(b) = text[a..].find(TO).map(|b| a + b + TO.len()) else { return text.to_string() };
    let rest = text[b..].strip_prefix('\n').unwrap_or(&text[b..]);
    format!("{}{rest}", &text[..a])
}

fn posix(c: &FetchConfig, app: &str) -> String {
    let auto = if c.auto { format!("\n  if [ -z \"$LEAFY_FETCH_DONE\" ] && [ -t 1 ]; then export LEAFY_FETCH_DONE=1; {app} fetch; fi") } else { String::new() };
    format!("{FROM}\ncase \"$LEAFY_SESSION$-\" in 1*i*)\n  alias fastfetch={}{auto};;\nesac\n{TO}\n", crate::proc::quote(&format!("{app} fetch")))
}

fn fish(c: &FetchConfig, app: &str) -> String {
    // A greeting that runs fastfetch itself (CachyOS) comes right after ours:
    // until the first prompt it is the same picture twice.
    let auto = if c.auto {
        format!("  if test -z \"$LEAFY_FETCH_DONE\"; and isatty stdout\n    set -gx LEAFY_FETCH_DONE 1\n    set -g __leafy_fetched 1\n    function __leafy_fetched_off --on-event fish_prompt; set -e __leafy_fetched; functions -e __leafy_fetched_off; end\n    {app} fetch\n  end\n")
    } else {
        String::new()
    };
    format!("if status is-interactive; and set -q LEAFY_SESSION\n  function fastfetch; set -q __leafy_fetched; and test (count $argv) -eq 0; and return; {app} fetch $argv; end\n{auto}end\n")
}

/// The names of the user's shells: `$SHELL`, and the account's own, which is
/// what a terminal starts (they may differ).
pub fn shells() -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").map(|m| m.uid().to_string()).unwrap_or_default();
    let users = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let own = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() > 6 && f[2] == uid).map(|f| f[6].to_string());
    let name = |p: String| p.rsplit('/').next().unwrap_or("").to_string();
    std::env::var("SHELL").ok().into_iter().chain(own).map(name).collect()
}

/// Put the block into the shells that are set up under `home`, or take it out.
/// `shells` are the user's own ([`shells`]): their files are made when they
/// are missing, as on a new account.
pub fn install(c: &FetchConfig, home: &Path, config: &Path, app: &Path, shells: &[String]) -> std::io::Result<()> {
    let app = crate::proc::quote(&app.to_string_lossy());
    let mine = |of: &str| shells.iter().any(|s| s == of);
    for (rc, of) in [(".bashrc", "bash"), (".zshrc", "zsh")] {
        let path = home.join(rc);
        let old = match std::fs::read_to_string(&path) {
            Ok(old) => old,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && mine(of) && c.on() => String::new(),
            // Not UTF-8 or not there: hands off.
            Err(_) => continue,
        };
        let mut new = without(&old);
        if c.on() && !new.contains(FROM) {
            if !new.is_empty() && !new.ends_with('\n') {
                new.push('\n');
            }
            new += &posix(c, &app);
        }
        if new != old {
            crate::fsio::save(&path, new.as_bytes())?;
        }
    }
    let file: PathBuf = config.join("fish/conf.d/leafy-fetch.fish");
    if c.on() && (mine("fish") || config.join("fish").is_dir()) {
        std::fs::create_dir_all(config.join("fish/conf.d"))?;
        crate::fsio::save(&file, fish(c, &app).as_bytes())?;
    } else if file.exists() {
        std::fs::remove_file(&file)?;
    }
    Ok(())
}

/// Out of every shell's files.
pub fn leave() -> std::io::Result<()> {
    let home = crate::paths::home();
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    install(&FetchConfig::default(), &home, &config, Path::new("leafy-app"), &[])
}

/// An older version's lines in the shells' files are brought up to date (at
/// the start of a session; `app`: `leafy-app`).
pub fn refresh(c: &FetchConfig, app: &Path) {
    let home = crate::paths::home();
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let file = config.join("fish/conf.d/leafy-fetch.fish");
    let old = std::fs::read_to_string(&file).is_ok_and(|f| f != fish(c, &crate::proc::quote(&app.to_string_lossy())));
    if old && c.on() && app.is_file() {
        let _ = install(c, &home, &config, app, &shells());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_goes_in_once_and_out_without_a_trace() {
        let d = std::env::temp_dir().join(format!("leafy-fetch-{}", std::process::id()));
        std::fs::create_dir_all(d.join("c/fish")).unwrap();
        let mine = "alias ll='ls -l'\nexport A=1\n";
        std::fs::write(d.join(".bashrc"), mine).unwrap();
        let mut c = FetchConfig { logo: "anim".into(), ..Default::default() };
        let go = |c: &FetchConfig| install(c, &d, &d.join("c"), Path::new("/opt/it's/leafy-app"), &["bash".into()]).unwrap();
        go(&c);
        c.auto = true;
        go(&c);
        let rc = std::fs::read_to_string(d.join(".bashrc")).unwrap();
        assert!(rc.starts_with(mine) && rc.matches(FROM).count() == 1 && rc.contains("LEAFY_FETCH_DONE"));
        // bash itself takes it, and it stays quiet outside Leafy.
        let run = |session: &str| {
            let o = std::process::Command::new("bash").args(["--noprofile", "--norc", "-ic", &format!("LEAFY_SESSION={session}; . {}; alias fastfetch", crate::proc::quote(&d.join(".bashrc").to_string_lossy()))]).output();
            o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        if let (Ok(inside), Ok(outside)) = (run("1"), run("")) {
            assert!(inside.contains("leafy-app"), "{inside}");
            assert!(outside.is_empty(), "{outside}");
        }
        assert!(d.join("c/fish/conf.d/leafy-fetch.fish").is_file());
        assert!(!d.join(".zshrc").exists());
        go(&FetchConfig::default());
        assert_eq!(std::fs::read_to_string(d.join(".bashrc")).unwrap(), mine);
        assert!(!d.join("c/fish/conf.d/leafy-fetch.fish").exists());
        let cut = format!("a\n{FROM}\nmine\n");
        assert_eq!(without(&cut), cut);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
