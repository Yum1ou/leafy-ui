//! The distribution's own packages, whichever manager it has: pacman, xbps
//! (Void), apk (Alpine), apt (Debian, Ubuntu), dnf (Fedora) or zypper
//! (openSUSE). Reading needs no rights; every change is a list of steps for
//! `pkexec`.

use crate::proc::on_path;
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pacman,
    Xbps,
    Apk,
    Apt,
    Dnf,
    Zypper,
}

use Kind::*;

/// Programs to run one after another, each with its arguments.
pub type Steps = Vec<Vec<String>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub name: String,
    pub version: String,
    pub about: String,
}

/// (Not by the distribution's name: its relatives have the same tools.)
pub fn kind() -> Option<Kind> {
    static KIND: OnceLock<Option<Kind>> = OnceLock::new();
    *KIND.get_or_init(|| [("pacman", Pacman), ("xbps-install", Xbps), ("apk", Apk), ("apt-get", Apt), ("dnf", Dnf), ("zypper", Zypper)].into_iter().find(|(c, _)| on_path(c)).map(|k| k.1))
}

fn text(args: &[&str]) -> String {
    let out = Command::new(args[0]).args(&args[1..]).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_string).collect()
}

/// `krita-5.3.3-r1` (apk) or `krita-6.0.5.1_1` (xbps).
fn cut_version(s: &str, kind: Kind) -> (&str, &str) {
    let at = match kind {
        Apk => s.rfind("-r").and_then(|i| s[..i].rfind('-')),
        _ => s.rfind('-'),
    };
    at.map_or((s, ""), |i| (&s[..i], &s[i + 1..]))
}

/// The rows of zypper's tables, their cells trimmed.
fn table(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines().skip_while(|l| !l.starts_with("--")).skip(1).map(|l| l.split('|').map(str::trim).collect::<Vec<_>>()).filter(|c| c.len() > 2)
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Pacman => "pacman",
            Xbps => "xbps",
            Apk => "apk",
            Apt => "apt",
            Dnf => "dnf",
            Zypper => "zypper",
        }
    }

    /// The manager's own package and the few the system does not start
    /// without, under this distribution's names.
    pub fn vital(self) -> &'static [&'static str] {
        match self {
            Pacman => &["base", "linux", "glibc"],
            Xbps => &["base-system", "base-files", "base-minimal", "xbps", "runit", "runit-void", "musl", "glibc", "eudev", "elogind", "dbus", "MesaLib"],
            Apk => &["alpine-base", "alpine-baselayout", "alpine-keys", "apk-tools", "busybox", "musl", "openrc", "eudev", "elogind", "dbus", "seatd"],
            Apt => &["apt", "dpkg", "libc6", "base-files", "init", "dbus", "network-manager", "policykit-1", "polkitd", "pkexec", "ubuntu-minimal"],
            Dnf => &["dnf", "dnf5", "rpm", "kernel", "kernel-core", "fedora-release", "setup", "dbus", "NetworkManager"],
            Zypper => &["zypper", "rpm", "kernel-default", "aaa_base", "dbus-1", "NetworkManager", "patterns-base-base"],
        }
    }

    pub fn search(self, q: &str) -> Vec<Found> {
        let some = |name: &str, version: &str, about: &str| Found { name: name.into(), version: version.into(), about: about.trim().into() };
        match self {
            Pacman => parse_pacman(&text(&["pacman", "-Ss", "--", q])),
            Xbps => parse_xbps(&text(&["xbps-query", "-Rs", q])),
            Apk => parse_apk(&text(&["apk", "search", "-v", "-d", "--", q])),
            Apt => text(&["apt-cache", "search", "--", q]).lines().filter_map(|l| l.split_once(" - ")).map(|(n, a)| some(n, "", a)).collect(),
            Dnf => {
                let mut seen = HashSet::new();
                // (From here to there the newest comes last.)
                let all = text(&["dnf", "-q", "repoquery", "--latest-limit=1", "--qf", "%{name}\t%{version}\t%{summary}\n", &format!("*{}*", q.replace(['*', '?', '['], ""))]);
                all.lines().filter_map(|l| { let p: Vec<&str> = l.splitn(3, '\t').collect(); (p.len() == 3 && seen.insert(p[0].to_string())).then(|| some(p[0], p[1], p[2])) }).collect()
            }
            Zypper => table(&text(&["zypper", "-n", "-q", "se", "-t", "package", "--", q])).map(|c| some(c[1], "", c[2])).collect(),
        }
    }

    /// The names of all there is to install.
    pub fn all(self) -> HashSet<String> {
        let t = match self {
            Pacman => text(&["pacman", "-Slq"]),
            Xbps => return parse_xbps(&text(&["xbps-query", "-Rs", ""])).into_iter().map(|f| f.name).collect(),
            Apk => text(&["apk", "search", "-q"]),
            Apt => text(&["apt-cache", "pkgnames"]),
            Dnf => text(&["dnf", "-q", "repoquery", "--qf", "%{name}\n"]),
            Zypper => return table(&text(&["zypper", "-n", "-q", "se", "-t", "package"])).map(|c| c[1].to_string()).collect(),
        };
        t.lines().map(str::to_string).collect()
    }

    /// Everything installed: (name, version).
    pub fn installed(self) -> Vec<(String, String)> {
        let pair = |l: &str| l.split_once(' ').map(|(n, v)| (n.to_string(), v.to_string()));
        match self {
            Pacman => text(&["pacman", "-Q"]).lines().filter_map(pair).collect(),
            Xbps => text(&["xbps-query", "-l"]).lines().filter_map(|l| l.split_whitespace().nth(1)).map(|p| cut_version(p, self)).map(|(n, v)| (n.into(), v.into())).collect(),
            Apk => text(&["apk", "info", "-v"]).lines().map(|p| cut_version(p, self)).map(|(n, v)| (n.into(), v.into())).collect(),
            Apt => text(&["dpkg-query", "-W", "-f", "${db:Status-Abbrev}${Package} ${Version}\n"]).lines().filter_map(|l| pair(l.strip_prefix("ii ")?)).collect(),
            Dnf | Zypper => text(&["rpm", "-qa", "--qf", "%{NAME} %{VERSION}\n"]).lines().filter_map(pair).collect(),
        }
    }

    /// The names somebody asked for, not brought along by others.
    pub fn chosen(self) -> HashSet<String> {
        let t = match self {
            Pacman => text(&["pacman", "-Qeq"]),
            Xbps => return text(&["xbps-query", "-m"]).lines().map(|p| cut_version(p, self).0.to_string()).collect(),
            Apk => return std::fs::read_to_string("/etc/apk/world").unwrap_or_default().lines().map(|l| l.split(['=', '<', '>', '~', '@']).next().unwrap_or(l).to_string()).collect(),
            Apt => text(&["apt-mark", "showmanual"]),
            Dnf => text(&["dnf", "-q", "repoquery", "--userinstalled", "--qf", "%{name}\n"]),
            Zypper => {
                let auto = std::fs::read_to_string("/var/lib/zypp/AutoInstalled").unwrap_or_default();
                let auto: HashSet<&str> = auto.lines().collect();
                return self.installed().into_iter().map(|p| p.0).filter(|n| !auto.contains(n.as_str())).collect();
            }
        };
        t.lines().map(str::to_string).collect()
    }

    /// Names with a newer version. (apk, apt: as of the last time the system
    /// fetched its lists, which takes an administrator.)
    pub fn updates(self) -> HashSet<String> {
        let first = |t: String| t.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect::<Vec<_>>();
        match self {
            Pacman => first(if on_path("checkupdates") { text(&["checkupdates"]) } else { text(&["pacman", "-Qu"]) }).into_iter().collect(),
            Xbps => first(text(&["xbps-install", "-Mun"])).iter().map(|p| cut_version(p, self).0.to_string()).collect(),
            Apk => text(&["apk", "version", "-l", "<"]).lines().skip(1).filter_map(|l| l.split_whitespace().next()).map(|p| cut_version(p, self).0.to_string()).collect(),
            Apt => text(&["apt-get", "-s", "dist-upgrade"]).lines().filter_map(|l| l.strip_prefix("Inst ")?.split(' ').next()).map(str::to_string).collect(),
            Dnf => first(text(&["dnf", "-q", "check-upgrade"])).iter().filter_map(|p| p.rsplit_once('.')).map(|p| p.0.to_string()).collect(),
            Zypper => table(&text(&["zypper", "-n", "-q", "lu"])).map(|c| c[2].to_string()).collect(),
        }
    }

    /// The package a file came with.
    pub fn owner(self, file: &Path) -> Option<String> {
        let f = &*file.to_string_lossy();
        let t = match self {
            Pacman => text(&["pacman", "-Qoq", f]),
            Xbps => text(&["xbps-query", "-o", f]).lines().next().and_then(|l| l.split_once(": ")).map(|x| cut_version(x.0, self).0.to_string()).unwrap_or_default(),
            Apk => text(&["apk", "info", "-W", f]).trim().rsplit_once(" is owned by ").map(|x| cut_version(x.1, self).0.to_string()).unwrap_or_default(),
            Apt => text(&["dpkg-query", "-S", f]).lines().find(|l| !l.starts_with("diversion ")).and_then(|l| l.split([':', ',']).next()).unwrap_or("").to_string(),
            Dnf | Zypper => text(&["rpm", "-qf", "--qf", "%{NAME}\n", f]).lines().find(|l| !l.contains(' ')).unwrap_or("").to_string(),
        };
        Some(t.lines().next()?.trim().to_string()).filter(|n| !n.is_empty())
    }

    /// The files of an installed package, with full paths.
    pub fn files(self, name: &str) -> Vec<String> {
        let t = match self {
            Pacman => text(&["pacman", "-Qlq", "--", name]),
            Xbps => text(&["xbps-query", "-f", name]),
            Apk => text(&["apk", "info", "-qL", name]),
            Apt => text(&["dpkg-query", "-L", name]),
            Dnf | Zypper => text(&["rpm", "-ql", "--", name]),
        };
        t.lines().filter(|l| !l.is_empty()).map(|l| l.split(" -> ").next().unwrap_or(l)).map(|l| if l.starts_with('/') { l.to_string() } else { format!("/{l}") }).collect()
    }

    /// Installed for others that are gone.
    pub fn orphans(self) -> Vec<String> {
        match self {
            Pacman => text(&["pacman", "-Qdtq"]).lines().map(str::to_string).collect(),
            Xbps => text(&["xbps-query", "-O"]).lines().map(|p| cut_version(p, self).0.to_string()).collect(),
            // It never leaves any.
            Apk => Vec::new(),
            Apt => text(&["apt-get", "-s", "autoremove"]).lines().filter_map(|l| l.strip_prefix("Remv ")?.split(' ').next()).map(str::to_string).collect(),
            Dnf => text(&["dnf", "-q", "repoquery", "--unneeded", "--qf", "%{name}\n"]).lines().map(str::to_string).collect(),
            Zypper => table(&text(&["zypper", "-n", "-q", "pa", "--unneeded"])).map(|c| c[2].to_string()).collect(),
        }
    }

    /// Where downloaded packages lie, and how to throw them away.
    pub fn downloads(self) -> (&'static str, Vec<String>) {
        let (dir, cmd) = match self {
            Pacman if on_path("paccache") => ("/var/cache/pacman/pkg", "pkexec paccache -rk2"),
            Pacman => ("/var/cache/pacman/pkg", "pkexec pacman -Sc --noconfirm"),
            Xbps => ("/var/cache/xbps", "pkexec xbps-remove -Oy"),
            Apk => ("/etc/apk/cache/", "pkexec apk cache clean"),
            Apt => ("/var/cache/apt/archives", "pkexec apt-get clean"),
            Dnf => ("/var/cache/libdnf5", "pkexec dnf -y clean packages"),
            Zypper => ("/var/cache/zypp/packages", "pkexec zypper -n clean"),
        };
        (dir, words(cmd))
    }

    fn with(self, cmd: &str, names: &[&str]) -> Vec<String> {
        // A name can't become an option.
        words(cmd).into_iter().chain(names.iter().filter(|n| !n.starts_with('-')).map(|n| n.to_string())).collect()
    }

    pub fn install(self, names: &[&str]) -> Vec<String> {
        if self == Xbps {
            // It installs nothing while it is old itself.
            let first = ["pkexec", "sh", "-c", "xbps-install -Suy xbps && exec xbps-install -y \"$@\"", "sh"].map(String::from);
            return first.into_iter().chain(self.with("", names).split_off(1)).collect();
        }
        let cmd = match self {
            Pacman => "pkexec pacman -S --noconfirm --needed --",
            Xbps => "",
            Apk => "pkexec apk add --update-cache",
            Apt => "pkexec env DEBIAN_FRONTEND=noninteractive apt-get install -y",
            Dnf => "pkexec dnf install -y",
            Zypper => "pkexec zypper -n install --auto-agree-with-licenses",
        };
        self.with(cmd, names)
    }

    pub fn remove(self, names: &[&str]) -> Vec<String> {
        let cmd = match self {
            Pacman => "pkexec pacman -Rns --noconfirm --",
            Xbps => "pkexec xbps-remove -Ry",
            Apk => "pkexec apk del",
            Apt => "pkexec env DEBIAN_FRONTEND=noninteractive apt-get autoremove -y",
            Dnf => "pkexec dnf remove -y",
            Zypper => "pkexec zypper -n remove --clean-deps",
        };
        self.with(cmd, names)
    }

    /// Bring the whole system up to date.
    pub fn upgrade(self) -> Steps {
        let one = |s: &str| words(s);
        match self {
            Pacman => vec![one("pkexec pacman -Syu --noconfirm")],
            // It refuses anything else until it is new itself.
            Xbps => vec![["pkexec", "sh", "-c", "xbps-install -Suy xbps && xbps-install -Suy"].map(String::from).to_vec()],
            Apk => vec![one("pkexec apk upgrade --update-cache")],
            Apt => vec![["pkexec", "sh", "-c", "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get -y dist-upgrade"].map(String::from).to_vec()],
            Dnf => vec![one("pkexec dnf upgrade -y --refresh")],
            // The rolling ones move as a whole.
            Zypper => {
                let id = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
                let rolling = id.lines().any(|l| l.starts_with("ID=") && (l.contains("tumbleweed") || l.contains("slowroll")));
                vec![one(if rolling { "pkexec zypper -n dup --auto-agree-with-licenses" } else { "pkexec zypper -n update --auto-agree-with-licenses" })]
            }
        }
    }

    /// Endings of package files it can install from the disk.
    pub fn file_kinds(self) -> &'static [&'static str] {
        match self {
            Pacman => &["zst", "xz"],
            Apt => &["deb"],
            Dnf | Zypper => &["rpm"],
            // (`.apk` is Android's here; xbps takes only repositories.)
            Xbps | Apk => &[],
        }
    }

    /// `path`: absolute.
    pub fn install_file(self, path: &str) -> Vec<String> {
        match self {
            Pacman => ["pkexec", "pacman", "-U", "--noconfirm", "--", path].map(String::from).to_vec(),
            _ => self.install(&[path]),
        }
    }

    /// What compiling LeafyUI's own apps takes.
    pub fn compiler(self) -> &'static [&'static str] {
        match self {
            Pacman => &["rust", "gcc", "pkgconf", "curl"],
            Xbps => &["rust", "cargo", "gcc", "pkgconf", "curl"],
            Apk => &["rust", "cargo", "build-base", "pkgconf", "curl"],
            Apt => &["rustc", "cargo", "build-essential", "pkg-config", "curl"],
            Dnf | Zypper => &["rust", "cargo", "gcc", "pkgconf-pkg-config", "curl"],
        }
    }
}

/// `pacman -Ss` and `yay -Ss --aur`: "repo/name version …", then an
/// indented line about it.
pub fn parse_pacman(text: &str) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for l in text.lines() {
        if l.starts_with(char::is_whitespace) {
            if let Some(p) = out.last_mut().filter(|p| p.about.is_empty()) {
                p.about = l.trim().into();
            }
        } else if let Some((name, rest)) = l.split_once(' ') {
            let name = name.rsplit('/').next().unwrap_or(name);
            out.push(Found { name: name.into(), version: rest.split(' ').next().unwrap_or("").into(), about: String::new() });
        }
    }
    out
}

/// "[-] krita-6.0.5.1_1   Painting …"
fn parse_xbps(text: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|l| l.get(4..))
        .filter_map(|l| {
            let (pkg, about) = l.split_once(' ').unwrap_or((l, ""));
            let (name, version) = cut_version(pkg, Xbps);
            (!name.is_empty()).then(|| Found { name: name.into(), version: version.into(), about: about.trim().into() })
        })
        .collect()
}

/// "krita-5.3.3-r1 - Free digital …"
fn parse_apk(text: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|l| l.split_once(" - "))
        .map(|(pkg, about)| {
            let (name, version) = cut_version(pkg, Apk);
            Found { name: name.into(), version: version.into(), about: about.trim().into() }
        })
        // Leave out what is only for programmers and translations.
        .filter(|f| !["-dev", "-doc", "-lang", "-dbg", "-pyc"].iter().any(|e| f.name.ends_with(e)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_managers_lists_are_read() {
        let p = parse_pacman("extra/krita 5.2.9-1 (kde) [installed]\n    Edit and paint images\n");
        assert_eq!((p[0].name.as_str(), p[0].version.as_str(), p[0].about.as_str()), ("krita", "5.2.9-1", "Edit and paint images"));
        let p = parse_xbps("[-] gmic-krita-3.5.0.1_2         GREYC's Magic\n[*] krita-6.0.5.1_1              Painting and image editing\n");
        assert_eq!((p[0].name.as_str(), p[1].name.as_str(), p[1].version.as_str(), p[1].about.as_str()), ("gmic-krita", "krita", "6.0.5.1_1", "Painting and image editing"));
        let p = parse_apk("krita-5.3.3-r1 - Free digital painting\nkrita-dev-5.3.3-r1 - Free (development files)\nyt-dlp-2026.1.1-r0 - Films\n");
        assert_eq!(p.iter().map(|f| (f.name.as_str(), f.version.as_str())).collect::<Vec<_>>(), [("krita", "5.3.3-r1"), ("yt-dlp", "2026.1.1-r0")]);
        let t = "\nS  | Name  | Summary          | Type\n---+-------+------------------+--------\n   | krita | Digital Painting | package\n";
        assert_eq!(table(t).map(|c| (c[1], c[2])).collect::<Vec<_>>(), [("krita", "Digital Painting")]);
    }

    #[test]
    fn a_name_is_never_an_option() {
        for k in [Pacman, Xbps, Apk, Apt, Dnf, Zypper] {
            assert!(!k.install(&["--root=/", "a b"]).iter().any(|w| w == "--root=/"));
            assert_eq!(k.install(&["--root=/", "a b"]).last().unwrap(), "a b");
            assert_eq!(k.remove(&["x"])[0], "pkexec");
        }
    }
}
