//! Pausing a game while the console screen is over it: `SIGSTOP` to the
//! window's process and everything it started, `SIGCONT` when it closes.
//! What was stopped is written down (`$XDG_RUNTIME_DIR/leafy-paused`), so a
//! game is let go even after the compositor died.

use std::path::PathBuf;

/// Never stopped, whatever started them: the desktop itself hangs on these.
const SAFE: &[&str] = &[
    "leafyui", "leafy-app", "Xwayland", "systemd", "init", "runit", "elogind", "dbus-daemon", "dbus-broker", "pipewire", "pipewire-pulse", "wireplumber", "Hyprland", "hyprland",
    "sway", "kwin_wayland", "gnome-shell", "plasmashell", "quickshell", "qs", "login", "sshd",
];

#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: i32,
    parent: i32,
    name: String,
    /// When it started: a number that comes back belongs to someone else.
    born: u64,
}

fn parse_stat(stat: &str) -> Option<Proc> {
    let (open, close) = (stat.find('(')?, stat.rfind(')')?);
    let rest: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    Some(Proc { pid: stat[..open].trim().parse().ok()?, parent: rest.get(1)?.parse().ok()?, name: stat[open + 1..close].into(), born: rest.get(19)?.parse().ok()? })
}

fn processes() -> Vec<Proc> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| parse_stat(&std::fs::read_to_string(e.path().join("stat")).ok()?))
        .collect()
}

/// `root` and all it started, without the safe ones and ourselves; nothing
/// when `root` itself is one of them.
fn tree(all: &[Proc], root: i32, me: i32) -> Vec<Proc> {
    let fine = |p: &Proc| p.pid > 1 && p.pid != me && !SAFE.contains(&p.name.as_str());
    let Some(first) = all.iter().find(|p| p.pid == root).filter(|p| fine(p)) else { return Vec::new() };
    let mut out = vec![first.clone()];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i].pid;
        for p in all {
            if p.parent == parent && fine(p) && !out.iter().any(|o| o.pid == p.pid) {
                out.push(p.clone());
            }
        }
        i += 1;
    }
    out
}

fn note() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("leafy-paused"))
}

/// Stop the game whose window process is `pid`. False: it is not one to stop.
pub fn stop(pid: i32) -> bool {
    thaw();
    let game = tree(&processes(), pid, std::process::id() as i32);
    if game.is_empty() {
        return false;
    }
    let list: String = game.iter().map(|p| format!("{} {}\n", p.pid, p.born)).collect();
    // Not written down, not stopped: it could stay frozen.
    if !note().is_some_and(|n| std::fs::write(n, list).is_ok()) {
        return false;
    }
    for p in &game {
        unsafe { libc::kill(p.pid, libc::SIGSTOP) };
    }
    true
}

/// Let go of whatever is stopped, also from an earlier session.
pub fn thaw() {
    let Some(file) = note() else { return };
    let Ok(list) = std::fs::read_to_string(&file) else { return };
    for line in list.lines() {
        let mut parts = line.split_whitespace().map(|v| v.parse::<u64>().ok());
        let (Some(Some(pid)), Some(Some(born))) = (parts.next(), parts.next()) else { continue };
        let still = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| parse_stat(&s)).is_some_and(|p| p.born == born);
        if still && pid > 1 {
            unsafe { libc::kill(pid as i32, libc::SIGCONT) };
        }
    }
    let _ = std::fs::remove_file(file);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, parent: i32, name: &str) -> Proc {
        Proc { pid, parent, name: name.into(), born: 1 }
    }

    #[test]
    fn a_game_goes_with_its_children_but_never_the_desktop() {
        let all = [p(1, 0, "systemd"), p(10, 1, "leafyui"), p(20, 10, "launch.sh"), p(21, 20, "game"), p(22, 21, "pipewire"), p(23, 21, "helper"), p(30, 10, "firefox")];
        let ids = |r: i32| tree(&all, r, 10).iter().map(|p| p.pid).collect::<Vec<_>>();
        assert_eq!(ids(20), [20, 21, 23]);
        for no in [0, 1, 10, 22, 99] {
            assert!(ids(no).is_empty(), "{no}");
        }
    }

    #[test]
    fn stat_lines_with_odd_names() {
        let line = "42 (a) b (c) S 7 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 12345 0";
        assert_eq!(parse_stat(line), Some(Proc { pid: 42, parent: 7, name: "a) b (c".into(), born: 12345 }));
        assert_eq!(parse_stat("nonsense"), None);
    }
}
