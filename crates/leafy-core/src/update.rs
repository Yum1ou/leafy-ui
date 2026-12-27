//! New versions of LeafyUI on GitHub. Nothing runs in the background: the
//! session asks once after it starts (and once a day while it stays on) and
//! that is one small question. `install.sh` leaves what was installed in
//! `share/leafyui/commit`: the commit, if known, and its date.

use crate::json;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const REPO: &str = "Yum1ou/leafy-ui";

/// Time between two questions.
pub const DAY: Duration = Duration::from_secs(86_400);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Version {
    /// 40 digits, or empty when it is not known.
    pub commit: String,
    /// `2026-12-27T02:20:03Z`: later ones sort later.
    pub date: String,
    /// What changed, in a line.
    pub about: String,
}

/// A safe download: `https` only.
pub fn curl(url: &str) -> Command {
    let mut c = Command::new("curl");
    c.args(["-fsSL", "--proto", "=https", "--retry", "2", "--connect-timeout", "15", "-A", "leafy-app", "--url"]).arg(url);
    c
}

/// Where this LeafyUI is installed (`/usr/local`); `None`: run from a build
/// folder.
pub fn prefix() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
    p.join("share/leafyui").is_dir().then_some(p)
}

/// What is installed.
pub fn here() -> Option<Version> {
    let text = std::fs::read_to_string(prefix()?.join("share/leafyui/commit")).ok()?;
    let (commit, date) = text.trim().split_once(' ')?;
    Some(Version { commit: commit.into(), date: date.into(), about: String::new() })
}

fn parse(text: &str) -> Option<Version> {
    let root = json::parse(text)?;
    let c = root.arr()?.first()?;
    let commit = c.get("sha")?.str()?.to_string();
    let info = c.get("commit")?;
    let date = info.get("committer")?.get("date")?.str()?.to_string();
    let about = info.get("message")?.str()?.lines().next().unwrap_or("").chars().take(120).collect();
    (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()) && date.len() == 20).then_some(Version { commit, date, about })
}

/// The newest commit that changed the programs; `None` when GitHub is silent.
pub fn newest() -> Option<Version> {
    let out = curl(&format!("https://api.github.com/repos/{REPO}/commits?path=crates&per_page=1")).stderr(Stdio::null()).output().ok()?;
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// Is `new` newer than `old`? A copy with changes of its own has no commit,
/// but it has the date of its newest file.
fn newer(old: &Version, new: &Version) -> bool {
    new.commit != old.commit && new.date > old.date
}

/// Ask now: the new version, if there is one.
pub fn find() -> Option<Version> {
    let old = here()?;
    newest().filter(|new| newer(&old, new))
}

fn mark() -> PathBuf {
    crate::paths::cache_dir().join("update-check")
}

/// The question of the day: only when a day has passed, not over a metered
/// network, and each version is told about once.
pub fn daily() -> Option<Version> {
    let age = std::fs::metadata(mark()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a < DAY) || here().is_none() {
        return None;
    }
    let paid = Command::new("nmcli").args(["-t", "-g", "GENERAL.METERED", "device", "show"]).stderr(Stdio::null()).output();
    if paid.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with("yes"))) {
        return None;
    }
    let new = newest()?;
    let told = std::fs::read_to_string(mark()).unwrap_or_default();
    let _ = std::fs::create_dir_all(crate::paths::cache_dir());
    let _ = crate::fsio::save(&mark(), new.commit.as_bytes());
    (told.trim() != new.commit && newer(&here()?, &new)).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_commit_is_an_update() {
        let sha = "a999e4e0a999e4e0a999e4e0a999e4e0a999e4e0";
        let text = format!(r#"[{{"sha":"{sha}","commit":{{"message":"New look\n\nmore","committer":{{"date":"2026-12-27T02:20:03Z"}}}}}}]"#);
        let new = parse(&text).unwrap();
        assert_eq!((new.commit.as_str(), new.about.as_str()), (sha, "New look"));
        let old = |commit: &str, date: &str| Version { commit: commit.into(), date: date.into(), about: String::new() };
        assert!(newer(&old("unknown", "2026-12-26T00:00:00Z"), &new));
        assert!(!newer(&old(sha, "2026-12-26T00:00:00Z"), &new));
        // Changes of one's own, made later.
        assert!(!newer(&old("unknown", "2026-12-28T00:00:00Z"), &new));
        assert!(parse("{}").is_none() && parse(r#"{"message":"rate limit"}"#).is_none());
    }
}
