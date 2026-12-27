//! System services under whichever init runs them: systemd, OpenRC (Alpine,
//! Gentoo) or runit (Void). Changes are shell commands that ask for the
//! password themselves.

use crate::proc::{on_path, quote};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Init {
    Systemd,
    OpenRc,
    Runit,
}

use Init::*;

pub fn init() -> Option<Init> {
    let there = |p: &str| Path::new(p).exists();
    if there("/run/systemd/system") {
        Some(Systemd)
    } else if there("/run/openrc") || (on_path("rc-service") && !there("/run/runit")) {
        Some(OpenRc)
    } else if there("/run/runit") || on_path("sv") {
        Some(Runit)
    } else {
        None
    }
}

fn link(name: &str) -> PathBuf {
    let dir = ["/var/service", "/service", "/run/runit/service"].into_iter().find(|d| Path::new(d).is_dir()).unwrap_or("/var/service");
    Path::new(dir).join(name)
}

impl Init {
    /// The first of `names` this system has.
    pub fn find<'a>(self, names: &[&'a str]) -> Option<&'a str> {
        let has = |n: &str| match self {
            Systemd => ["/usr/lib/systemd/system", "/lib/systemd/system", "/etc/systemd/system"].iter().any(|d| Path::new(d).join(n).exists()),
            OpenRc => !n.contains('.') && Path::new("/etc/init.d").join(n).exists(),
            Runit => !n.contains('.') && Path::new("/etc/sv").join(n).is_dir(),
        };
        names.iter().copied().find(|n| has(n))
    }

    /// Does it start with the system?
    pub fn on(self, name: &str) -> bool {
        match self {
            Systemd => Command::new("systemctl").args(["is-enabled", name]).output().is_ok_and(|o| o.stdout.trim_ascii() == b"enabled"),
            OpenRc => ["default", "boot", "sysinit"].iter().any(|l| Path::new("/etc/runlevels").join(l).join(name).exists()),
            Runit => link(name).symlink_metadata().is_ok(),
        }
    }

    /// Start (or stop) it now and with the system. As root when `root`:
    /// no question of its own.
    pub fn switch(self, name: &str, on: bool, root: bool) -> String {
        let n = quote(name);
        let cmd = match (self, on) {
            (Systemd, true) => return format!("systemctl enable --now {n}"),
            (Systemd, false) => return format!("systemctl disable --now {n}"),
            (OpenRc, true) => format!("rc-update add {n} default; rc-service {n} start"),
            (OpenRc, false) => format!("rc-service {n} stop; rc-update del {n}"),
            (Runit, true) => format!("ln -sfn /etc/sv/{n} {}", quote(&link(name).to_string_lossy())),
            (Runit, false) => format!("rm -f {}", quote(&link(name).to_string_lossy())),
        };
        if root { cmd } else { format!("pkexec sh -c {}", quote(&cmd)) }
    }
}

/// Network time, by the name of its service.
pub const CLOCKS: &[&str] = &["chronyd", "ntpd", "openntpd", "busybox-ntpd", "ntpsec"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_init_gets_its_own_words() {
        assert_eq!(Systemd.switch("cups.socket", true, false), "systemctl enable --now 'cups.socket'");
        assert!(OpenRc.switch("sshd", true, true).starts_with("rc-update add 'sshd' default"));
        assert!(Runit.switch("sshd", true, false).starts_with("pkexec sh -c "));
        assert!(Runit.switch("sshd", false, true).starts_with("rm -f '/"));
        assert_eq!(Runit.find(&["bluetooth.service"]), None);
    }
}
