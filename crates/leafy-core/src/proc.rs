//! Child-process helpers that never block the frame loop.
//!
//! The shell talks to the desktop through tiny CLI tools (`playerctl`,
//! `wpctl`). Spawning one costs a fork/exec — tens of milliseconds when the
//! machine is busy — so it must never happen on the thread that builds
//! frames. These helpers are meant for worker threads: they bound the run
//! time (a wedged D-Bus or PipeWire socket would otherwise hang the worker
//! forever) and always reap what they start.

use std::io::{BufRead, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Start a long-running `cmd` (`playerctl --follow`, `pactl subscribe`) and
/// hand the stdout lines that pass `keep` to the returned channel, from a
/// reader thread. One process for as long as it runs, instead of a new one
/// every poll. The channel disconnects when the command ends; dropping the
/// receiver ends the command at its next line. `None`: it did not start.
pub fn follow_lines(cmd: &mut Command, keep: fn(&str) -> bool) -> Option<std::sync::mpsc::Receiver<String>> {
    die_with_parent(cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if keep(&line) && tx.send(line).is_err() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    std::thread::Builder::new().name("leafy-follow".into()).spawn(reader).ok()?;
    Some(rx)
}

/// A follower runs as long as its reader, so it has to go when we do: a
/// killed compositor or a closed window used to leave its `playerctl
/// --follow` and `pactl subscribe` behind for good (a hundred of them after
/// a day of restarts, most of a gigabyte). The kernel sends SIGTERM when the
/// thread that started the child ends — always a long-lived worker here.
pub(crate) fn die_with_parent(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
            fn getppid() -> i32;
        }
        const PR_SET_PDEATHSIG: i32 = 1;
        const SIGTERM: u64 = 15;
        let parent = std::process::id() as i32;
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                prctl(PR_SET_PDEATHSIG, SIGTERM, 0, 0, 0);
                // The parent may already have gone before the line above.
                if getppid() != parent {
                    return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
                }
                Ok(())
            });
        }
    }
}

/// Run `cmd`, returning its stdout when it exits successfully within
/// `timeout`. A command that hangs is killed and reaped.
pub fn run_capture(cmd: &mut Command, timeout: Duration) -> Option<String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut bytes = Vec::new();
                let _ = stdout.read_to_end(&mut bytes);
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(6));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Children started with [`spawn_detached`] that may still be running.
static SPAWNED: Mutex<Vec<Child>> = Mutex::new(Vec::new());

/// Start `sh -c <command>` without waiting for it. The child is remembered
/// so [`reap_finished`] can collect its exit status later; without that every
/// launched app (and every `wpctl` volume step) would stay a zombie until the
/// compositor exits.
/// `:N` of the compositor's own Xwayland, `u32::MAX` while none runs.
static X_DISPLAY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Apps started from now on find X11 apps' display here (`None`: no
/// Xwayland of ours; whatever `DISPLAY` the session had stays).
pub fn set_x_display(display: Option<u32>) {
    X_DISPLAY.store(display.unwrap_or(u32::MAX), std::sync::atomic::Ordering::Relaxed);
}

pub fn spawn_detached(command: &str) -> std::io::Result<()> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    let display = X_DISPLAY.load(std::sync::atomic::Ordering::Relaxed);
    if display != u32::MAX {
        cmd.env("DISPLAY", format!(":{display}"));
    }
    usual_priority(&mut cmd);
    let child = cmd.spawn()?;
    if let Ok(mut list) = SPAWNED.lock() {
        list.push(child);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
extern "C" {
    fn getpriority(which: i32, who: u32) -> i32;
    fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    fn syscall(num: i64, ...) -> i64;
}

/// Out of the "idle" disk class a login manager may have been put in (its
/// session has it too: apps then start last of all). Any user may do that.
pub fn usual_disk_class() {
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    // SAFETY: plain system calls about this process.
    unsafe {
        const GET: i64 = if cfg!(target_arch = "x86_64") { 252 } else { 31 };
        const SET: i64 = if cfg!(target_arch = "x86_64") { 251 } else { 30 };
        const IDLE: i64 = 3;
        if syscall(GET, 1i64, 0i64) >> 13 == IDLE {
            syscall(SET, 1i64, 0i64, (2i64 << 13) | 4);
        }
    }
}

/// The compositor may run ahead of the others; what it starts must not.
fn usual_priority(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only system calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if getpriority(0, 0) < 0 {
                    setpriority(0, 0, 0);
                }
                Ok(())
            });
        }
    }
}

/// Collect every spawned child that has exited. Cheap (`waitpid(WNOHANG)` per
/// live child); call about once a second.
pub fn reap_finished() -> usize {
    let Ok(mut list) = SPAWNED.lock() else {
        return 0;
    };
    list.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    list.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_stdout_of_a_successful_command() {
        let out = run_capture(Command::new("sh").args(["-c", "printf hello"]), Duration::from_secs(5));
        assert_eq!(out.as_deref(), Some("hello"));
    }

    #[test]
    fn failing_command_yields_none() {
        let out = run_capture(Command::new("sh").args(["-c", "exit 3"]), Duration::from_secs(5));
        assert!(out.is_none());
        let missing = run_capture(&mut Command::new("leafy-no-such-binary-xyz"), Duration::from_secs(1));
        assert!(follow_lines(&mut Command::new("leafy-no-such-binary-xyz"), |_| true).is_none());
        // A follower still starts and reads with the parent-death signal set.
        let lines = follow_lines(Command::new("sh").args(["-c", "echo one; echo two"]), |_| true).unwrap();
        let got: Vec<String> = lines.iter().collect();
        assert_eq!(got, ["one", "two"]);
        assert!(missing.is_none());
    }

    #[test]
    fn hung_command_is_killed_at_the_deadline() {
        let start = Instant::now();
        let out = run_capture(Command::new("sh").args(["-c", "sleep 30"]), Duration::from_millis(150));
        assert!(out.is_none());
        assert!(start.elapsed() < Duration::from_secs(3), "must not wait for the child");
    }

    #[test]
    fn finished_children_are_reaped() {
        spawn_detached("true").unwrap();
        let mut left = usize::MAX;
        for _ in 0..200 {
            left = reap_finished();
            if left == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(left, 0, "a finished child must not stay in the table");
    }
}

/// One argument for `sh -c`.
/// Other programs of the same user can neither read this one's memory nor
/// take what it has open.
pub fn hide() {
    extern "C" {
        fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
    }
    const PR_SET_DUMPABLE: i32 = 4;
    unsafe { prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) };
}

/// Is there such a program?
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
