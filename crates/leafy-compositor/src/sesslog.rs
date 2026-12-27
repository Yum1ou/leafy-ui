//! What a session on the real screen had to say. Started from a login
//! screen its messages go nowhere, so nobody can tell afterwards what went
//! wrong: they go to `~/.cache/leafyui/session.log` instead (the one before
//! is kept as `session.old.log`). Never more than 1 MiB.

use std::os::fd::AsRawFd as _;
use std::path::Path;

const LIMIT: u64 = 1 << 20;

extern "C" {
    fn dup2(old: i32, new: i32) -> i32;
}

pub struct Log(std::fs::File);

/// Sends stderr of this process (and of what it starts) to the log.
pub fn start() -> Option<Log> {
    let log = open(&leafy_core::paths::cache_dir())?;
    // SAFETY: both are open descriptors; 2 is replaced on purpose.
    (unsafe { dup2(log.0.as_raw_fd(), 2) } >= 0).then_some(log)
}

fn open(dir: &Path) -> Option<Log> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join("session.log");
    let _ = std::fs::rename(&path, dir.join("session.old.log"));
    std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(Log)
}

impl Log {
    /// A talkative program can't fill the disk: too long starts again.
    pub fn trim(&self) {
        if self.0.metadata().is_ok_and(|m| m.len() > LIMIT) {
            let _ = self.0.set_len(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn keeps_the_last_one_and_stays_small() {
        let dir = std::env::temp_dir().join(format!("leafy-sesslog-{}", std::process::id()));
        open(&dir).unwrap().0.write_all(b"first").unwrap();
        let mut log = open(&dir).unwrap();
        assert_eq!(std::fs::read(dir.join("session.old.log")).unwrap(), b"first");
        log.0.write_all(b"second").unwrap();
        log.trim();
        assert_eq!(std::fs::read(dir.join("session.log")).unwrap(), b"second");
        log.0.write_all(&vec![b'x'; LIMIT as usize]).unwrap();
        log.trim();
        log.0.write_all(b"new").unwrap();
        assert_eq!(std::fs::read(dir.join("session.log")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }
}
