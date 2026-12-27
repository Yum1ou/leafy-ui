//! The walls of the Sandbox: a new root of its own, its own processes, and no
//! network unless asked for. Only the kernel's namespaces: no helper program,
//! no root.
//!
//! The system's folders are the bottom of an overlay whose top is thrown away
//! afterwards, so things can be installed as usual: inside, the first user is
//! "root" of that copy, and `sudo` is a request to it (`serve_root`). For the
//! real system it is still the plain user, and one who sees next to nothing.
//!
//! What stays outside: the home folder, other drives, `/run` with its
//! sockets (D-Bus, sound, the desktop itself). The desktop inside gets one
//! connection to the one outside, which its programs never see.

use std::ffi::CString;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{IntoRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub network: bool,
    pub sound: bool,
    /// Files and folders to put in `~/Files`.
    pub files: Vec<PathBuf>,
    /// A real folder, writable from inside as `~/Shared`.
    pub shared: Option<PathBuf>,
    pub wallpaper: Option<PathBuf>,
}

/// What the wallpaper is called inside, in the home folder.
pub fn wallpaper_name(p: &Path) -> String {
    format!(".wallpaper.{}", p.extension().unwrap_or_default().to_string_lossy())
}

/// The home folder inside.
pub const HOME: &str = "/home/leafy";

/// The user's number outside (inside they are root until the desktop starts).
static OWNER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Ways to ask for root; all of them lead to `serve_root`.
pub const SUDO: [&str; 3] = ["sudo", "pkexec", "doas"];
const ROOT_SOCKET: &str = "/run/leafy/root";

const DEVICES: [&str; 7] = ["null", "zero", "full", "random", "urandom", "tty", "fuse"];

fn c(p: impl AsRef<Path>) -> CString {
    CString::new(p.as_ref().as_os_str().as_bytes()).unwrap_or_default()
}

fn check(r: libc::c_long, what: &str) -> Result<()> {
    if r < 0 { Err(Error::new(Error::last_os_error().kind(), format!("{what}: {}", Error::last_os_error()))) } else { Ok(()) }
}

fn mount(src: &str, to: &Path, kind: &str, flags: libc::c_ulong, data: &str) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let (src, dst, kind, data) = (c(src), c(to), c(kind), c(data));
    check(unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), kind.as_ptr(), flags, data.as_ptr().cast()) } as _, &format!("mount {}", to.display()))
}

/// Show `src` at `to`, with all that is mounted in it.
fn bind(src: &Path, to: &Path, writable: bool) -> Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(to)?;
    } else {
        to.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        std::fs::File::create(to)?;
    }
    let (s, d) = (c(src), c(to));
    check(unsafe { libc::mount(s.as_ptr(), d.as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REC, std::ptr::null()) } as _, &format!("bind {}", src.display()))?;
    if writable {
        return Ok(());
    }
    // struct mount_attr { set, clear, propagation, userns_fd }; read-only
    // and no set-uid, for the whole tree.
    let attr: [u64; 4] = [1 | 2, 0, 0, 0];
    check(unsafe { libc::syscall(442, libc::AT_FDCWD, d.as_ptr(), libc::AT_RECURSIVE, attr.as_ptr(), std::mem::size_of_val(&attr)) }, &format!("read-only {}", src.display()))
}

/// Files that start a program: they get a copy, which can be made executable.
pub fn is_program(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["appimage", "exe", "msi", "sh", "run", "bin", "x86_64"].contains(&ext.as_str())
}

/// Folders alone, ours, as a layer over the system's: what lies in a folder
/// of ours can be added to and taken away.
fn skeleton(from: &Path, to: &Path) {
    let _ = std::fs::create_dir(to);
    for e in std::fs::read_dir(from).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        skeleton(&e.path(), &to.join(e.file_name()));
    }
}

/// `/name` of the system at `to`, writable: changes go to `layer`.
fn copy_of(name: &str, root: &Path, layer: &Path) -> Result<()> {
    let from = Path::new("/").join(name);
    let (bones, top, work) = (layer.join("bones").join(name), layer.join("top").join(name), layer.join("work").join(name));
    for d in [&bones, &top, &work] {
        std::fs::create_dir_all(d)?;
    }
    skeleton(&from, &bones);
    if name == "usr" {
        for n in SUDO {
            let _ = std::os::unix::fs::symlink(format!("/run/leafy/bin/{n}"), bones.join("bin").join(n));
        }
    }
    if name == "etc" {
        settings(&top);
    }
    let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\").replace(':', "\\:").replace(',', "\\,");
    let data = format!("lowerdir={}:{},upperdir={},workdir={},userxattr", esc(&bones), esc(&from), esc(&top), esc(&work));
    // (Where the kernel can't, it is there to read only.)
    mount("overlay", &root.join(name), "overlay", libc::MS_NODEV, &data).or_else(|_| bind(&from, &root.join(name), false))
}

/// System settings that differ inside.
fn settings(etc: &Path) {
    let put = |name: &str, text: String| {
        let to = etc.join(name);
        let _ = to.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(to, text);
    };
    let uid = OWNER.load(std::sync::atomic::Ordering::Relaxed);
    let read = |p: &str| std::fs::read_to_string(p).ok();
    // The user has another name and home.
    if let Some(t) = read("/etc/passwd") {
        let me = format!("leafy:x:{uid}:{uid}::{HOME}:/bin/sh");
        put("passwd", t.lines().map(|l| if l.split(':').nth(2) == Some(&uid.to_string()) { me.clone() } else { l.to_string() } + "\n").collect());
    }
    // There is one user here, so package managers can't change to another.
    if let Some(t) = read("/etc/pacman.conf") {
        let t: String = t.lines().filter(|l| !l.trim_start().starts_with("DownloadUser")).map(|l| l.to_string() + if l.trim() == "[options]" { "\nDisableSandbox\n" } else { "\n" }).collect();
        put("pacman.conf", t);
    }
    // Steps that may stop an installation are about the real system (its
    // snapshots, its boot loader): not here.
    for h in std::fs::read_dir("/usr/share/libalpm/hooks").into_iter().flatten().flatten() {
        if std::fs::read_to_string(h.path()).is_ok_and(|t| t.contains("AbortOnFail")) || h.file_name().to_string_lossy().contains("snap") {
            let hooks = etc.join("pacman.d/hooks");
            let _ = std::fs::create_dir_all(&hooks);
            let _ = std::os::unix::fs::symlink("/dev/null", hooks.join(h.file_name()));
        }
    }
    if Path::new("/etc/apt").is_dir() {
        put("apt/apt.conf.d/99leafy", "APT::Sandbox::User \"root\";\n".into());
    }
}

/// The databases of package managers; the rest of `/var` is nobody's business.
const DATABASES: [&str; 8] = ["var/lib/pacman", "var/lib/dpkg", "var/lib/apt", "var/lib/dnf", "var/lib/rpm", "var/lib/zypp", "var/db/xbps", "var/cache/apt"];

/// The system part: what programs need to run, nothing of the user's.
fn system(root: &Path, layer: &Path) -> Result<()> {
    mount("tmpfs", &layer.join("bones"), "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=755")?;
    for name in ["usr", "etc", "opt", "bin", "sbin", "lib", "lib64", "lib32"].into_iter().chain(DATABASES) {
        let from = Path::new("/").join(name);
        match std::fs::read_link(&from) {
            Ok(to) => std::os::unix::fs::symlink(to, root.join(name))?,
            Err(_) if from.is_dir() => copy_of(name, root, layer)?,
            Err(_) => {}
        }
    }
    for name in ["nix", "gnu"].iter().filter(|n| Path::new("/").join(n).is_dir()) {
        bind(&Path::new("/").join(name), &root.join(name), false)?;
    }
    // The graphics drivers look the card up there.
    bind(Path::new("/sys"), &root.join("sys"), false)?;
    mount("proc", &root.join("proc"), "proc", libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC, "")?;
    let dev = root.join("dev");
    mount("tmpfs", &dev, "tmpfs", libc::MS_NOSUID | libc::MS_NOEXEC, "mode=755,size=1m")?;
    for d in DEVICES {
        let from = Path::new("/dev").join(d);
        if from.exists() {
            bind(&from, &dev.join(d), true)?;
        }
    }
    let cards = std::fs::read_dir("/dev")?.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n == "dri" || n.to_string_lossy().starts_with("nvidia")));
    for card in cards {
        bind(&card, &dev.join(card.file_name().unwrap_or_default()), true)?;
    }
    mount("tmpfs", &dev.join("shm"), "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=1777")?;
    mount("devpts", &dev.join("pts"), "devpts", libc::MS_NOSUID | libc::MS_NOEXEC, "newinstance,ptmxmode=0666,mode=620")?;
    for (name, to) in [("ptmx", "pts/ptmx"), ("fd", "/proc/self/fd"), ("stdin", "/proc/self/fd/0"), ("stdout", "/proc/self/fd/1"), ("stderr", "/proc/self/fd/2")] {
        std::os::unix::fs::symlink(to, dev.join(name))?;
    }
    for d in ["tmp", "var/tmp", "var/log", "var/cache", "run", "home", "root"] {
        std::fs::create_dir_all(root.join(d))?;
    }
    Ok(())
}

/// The whole new root, at `root`; the runtime folder inside.
fn furnish(root: &Path, layer: &Path, plan: &Plan, config: &str) -> Result<String> {
    mount("tmpfs", root, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=755")?;
    system(root, layer)?;
    let uid = OWNER.load(std::sync::atomic::Ordering::Relaxed);
    let run = format!("/run/user/{uid}");
    let inside = |p: &str| root.join(p.trim_start_matches('/'));
    std::fs::create_dir_all(inside(&run))?;
    std::fs::set_permissions(inside(&run), std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    if plan.network {
        // Often a link to what a service wrote in /run.
        if let Ok(real) = std::fs::canonicalize("/etc/resolv.conf") {
            if !real.starts_with("/etc") {
                let to = inside(&real.to_string_lossy());
                to.parent().map_or(Ok(()), std::fs::create_dir_all)?;
                std::fs::copy(&real, to)?;
            }
        }
    }
    let outside = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| run.clone());
    if plan.sound {
        for s in ["pipewire-0", "pulse/native"] {
            let from = Path::new(&outside).join(s);
            if from.exists() {
                bind(&from, &inside(&run).join(s), true)?;
            }
        }
    }
    // LeafyUI itself, where it is not a part of the system.
    let exe = std::env::current_exe()?;
    let bin = inside("/run/leafy/bin");
    for n in SUDO {
        bind(&exe, &bin.join(n), false)?;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = exe.parent().map(Path::to_path_buf).into_iter().chain(std::env::split_paths(&path)).collect();
    if let Some(dir) = dirs.iter().find(|d| d.join("leafyui").is_file()).filter(|d| !d.starts_with("/usr")) {
        for n in ["leafyui", "leafyctl", "leafy-app"] {
            if dir.join(n).is_file() {
                bind(&dir.join(n), &bin.join(n), false)?;
            }
        }
        let share = dir.with_file_name("share").join("leafyui");
        if share.is_dir() {
            bind(&share, &inside("/run/leafy/share/leafyui"), false)?;
        }
    }
    // Files dragged in and out pass through here (`gate.rs`).
    for d in ["in", "out"] {
        bind(&layer.join(d), &inside("/run/leafy").join(d), true)?;
    }
    bind(&layer.join("home"), &inside(HOME), true)?;
    let home = inside(HOME);
    for d in ["Files", "Desktop", "Documents", "Downloads", "Pictures", ".config/leafyui"] {
        std::fs::create_dir_all(home.join(d))?;
    }
    std::fs::write(home.join(".config/leafyui/leafy.conf"), config)?;
    if let Some(p) = &plan.shared {
        bind(p, &home.join("Shared"), true)?;
    }
    for f in &plan.files {
        let Some(name) = f.file_name() else { continue };
        let to = home.join("Files").join(name);
        if to.exists() {
            continue;
        }
        if f.is_file() && is_program(f) {
            std::fs::copy(f, &to)?;
            std::fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        } else {
            bind(f, &to, false)?;
        }
    }
    // The wallpaper, wherever it was.
    if let Some(w) = plan.wallpaper.as_ref().filter(|w| w.is_file()) {
        std::fs::copy(w, home.join(wallpaper_name(w)))?;
    }
    Ok(run)
}

fn connect_outside() -> Result<RawFd> {
    let name = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let fd = std::os::unix::net::UnixStream::connect(Path::new(&dir).join(name))?.into_raw_fd();
    Ok(fd)
}

pub fn wait(pid: i32) -> i32 {
    let mut st = 0;
    while unsafe { libc::waitpid(pid, &mut st, 0) } < 0 {
        if Error::last_os_error().kind() != ErrorKind::Interrupted {
            return 1;
        }
    }
    if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) }
}

/// Die with whoever started us.
fn leash() {
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
}

/// Run `argv` inside. Returns its exit code when it, and with it everything
/// else inside, is gone. Call it before any thread is started.
/// `layer`: an empty folder for all that changes; `talk` becomes number 4
/// inside, `outside` runs here meanwhile.
pub fn run(plan: &Plan, config: &str, layer: &Path, talk: RawFd, argv: &[&str], outside: impl FnOnce()) -> Result<i32> {
    leash();
    for d in ["in", "out", "home", "stage", "taken", "bones"] {
        std::fs::create_dir_all(layer.join(d))?;
    }
    let display = connect_outside().ok();
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    OWNER.store(uid, std::sync::atomic::Ordering::Relaxed);
    let mut apart = libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC | libc::CLONE_NEWUTS | libc::CLONE_NEWCGROUP;
    if !plan.network {
        apart |= libc::CLONE_NEWNET;
    }
    // (This process stays outside, to pass files on.)
    let first = unsafe { libc::fork() };
    check(first as _, "fork")?;
    if first > 0 {
        unsafe { libc::close(talk) };
        display.map(|fd| unsafe { libc::close(fd) });
        outside();
        return Ok(wait(first));
    }
    leash();
    check(unsafe { libc::unshare(apart) } as _, "this system does not let programs make a sandbox (user namespaces)")?;
    std::fs::write("/proc/self/setgroups", "deny")?;
    std::fs::write("/proc/self/uid_map", format!("0 {uid} 1"))?;
    std::fs::write("/proc/self/gid_map", format!("0 {gid} 1"))?;
    // The process numbers are new only for children.
    let first = unsafe { libc::fork() };
    check(first as _, "fork")?;
    if first > 0 {
        unsafe { libc::close(talk) };
        std::process::exit(wait(first));
    }
    // The first process inside: when it ends, the kernel ends the rest.
    let code = match inside(plan, config, layer, talk, argv, display, (uid, gid)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("leafy-app sandbox: {e}");
            125
        }
    };
    std::process::exit(code)
}

fn inside(plan: &Plan, config: &str, layer: &Path, talk: RawFd, argv: &[&str], display: Option<RawFd>, (uid, gid): (u32, u32)) -> Result<i32> {
    leash();
    // Nothing done here shows outside.
    check(unsafe { libc::mount(std::ptr::null(), c"/".as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()) } as _, "private mounts")?;
    // A place of ours, so that it covers no file that is to be shown.
    let root = &leafy_core::paths::runtime_dir().join("leafy-sandbox");
    std::fs::create_dir_all(root)?;
    let run = furnish(root, layer, plan, config)?;
    std::env::set_current_dir(root)?;
    let here = c".".as_ptr();
    check(unsafe { libc::syscall(libc::SYS_pivot_root, here, here) }, "pivot_root")?;
    check(unsafe { libc::umount2(here, libc::MNT_DETACH) } as _, "leaving the old root")?;
    std::env::set_current_dir(HOME)?;
    unsafe {
        libc::sethostname(c"sandbox".as_ptr(), 7);
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        libc::setsid();
    }
    if !keep_apart() && plan.network {
        // Without a network of its own, and without this, programs could
        // reach the desktop outside through sockets that are no files.
        return Err(Error::other("the Internet in a sandbox takes Linux 6.12 or newer, with Landlock"));
    }
    // Whoever asks for root gets it: it is root of nothing real.
    let door = std::os::unix::net::UnixListener::bind(ROOT_SOCKET)?;
    let root_of_all = unsafe { libc::fork() };
    check(root_of_all as _, "fork")?;
    if root_of_all == 0 {
        unsafe { libc::close(talk) };
        display.map(|fd| unsafe { libc::close(fd) });
        serve_root(door);
    }
    drop(door);
    let child = unsafe { libc::fork() };
    check(child as _, "fork")?;
    if child > 0 {
        leafy_core::proc::hide();
        display.map(|fd| unsafe { libc::close(fd) });
        unsafe { libc::close(talk) };
        // Collect the dead until the desktop itself is among them.
        loop {
            let mut st = 0;
            let who = unsafe { libc::waitpid(-1, &mut st, 0) };
            if who == child {
                return Ok(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) });
            }
            if who < 0 && Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                return Ok(1);
            }
        }
    }
    // An ordinary user again, for programs that refuse to be root.
    check(unsafe { libc::unshare(libc::CLONE_NEWUSER) } as _, "the user inside")?;
    std::fs::write("/proc/self/uid_map", format!("{uid} 0 1"))?;
    std::fs::write("/proc/self/gid_map", format!("{gid} 0 1"))?;
    // Only the three usual files and the two connections go on.
    unsafe {
        // (Out of the way of 3 and 4 first.)
        let talk = libc::fcntl(talk, libc::F_DUPFD, 10);
        let screen = display.map(|fd| libc::fcntl(fd, libc::F_DUPFD, 10));
        libc::close(3);
        if let Some(fd) = screen {
            libc::dup2(fd, 3);
        }
        libc::dup2(talk, 4);
        libc::syscall(libc::SYS_close_range, 5, u32::MAX, 0);
    }
    let kept: Vec<(String, String)> = std::env::vars().filter(|(k, _)| ["LANG", "TERM", "LEAFY_GPU_BACKDROP"].contains(&k.as_str()) || k.starts_with("LC_")).collect();
    let mut cmd = std::process::Command::new(argv[0]);
    cmd.args(&argv[1..]).env_clear().envs(kept).env("HOME", HOME).env("USER", "leafy").env("SHELL", "/bin/sh").env("PATH", "/run/leafy/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin").env("XDG_RUNTIME_DIR", &run).env("XDG_SESSION_TYPE", "wayland").env("LEAFY_SANDBOX", "4").env("APPIMAGE_EXTRACT_AND_RUN", "1");
    if display.is_some() {
        cmd.env("WAYLAND_SOCKET", "3");
    }
    Err(std::os::unix::process::CommandExt::exec(&mut cmd))
}

/// Run what `sudo` and its like ask for, with their files and folder.
fn serve_root(door: std::os::unix::net::UnixListener) -> ! {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    for mut client in door.incoming().flatten() {
        std::thread::spawn(move || {
            let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
            let mut len = std::mem::size_of_val(&who) as libc::socklen_t;
            // SAFETY: `who` is as large as `len` says.
            unsafe { libc::getsockopt(client.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &mut len) };
            let proc_ = PathBuf::from(format!("/proc/{}", who.pid));
            let list = |f: &str| -> Vec<std::ffi::OsString> {
                let all = std::fs::read(proc_.join(f)).unwrap_or_default();
                all.split(|b| *b == 0).map(|a| std::os::unix::ffi::OsStringExt::from_vec(a.to_vec())).collect()
            };
            let files = take_files(&client);
            let mut args = list("cmdline");
            args.pop();
            let run = || -> Result<i32> {
                let (set, words) = asked_for(&args.iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>());
                let Some(first) = words.first() else { return Ok(0) };
                let mut files = files.into_iter();
                let mut file = || files.next().map_or_else(std::process::Stdio::null, std::process::Stdio::from);
                let env = list("environ").into_iter().filter_map(|e| e.to_str().and_then(|e| e.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())));
                let mut cmd = std::process::Command::new(first);
                cmd.args(&words[1..]).env_clear().envs(env).envs(set).env("HOME", "/root").env("USER", "root").env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/run/leafy/bin");
                cmd.current_dir(std::fs::read_link(proc_.join("cwd")).unwrap_or_else(|_| "/".into())).stdin(file()).stdout(file()).stderr(file());
                std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
                let mut child = cmd.spawn()?;
                client.set_read_timeout(Some(std::time::Duration::from_millis(100)))?;
                loop {
                    if let Some(st) = child.try_wait()? {
                        return Ok(st.code().unwrap_or(1));
                    }
                    // Whoever asked is gone (Ctrl+C): so is this.
                    if matches!((&client).read(&mut [0]), Ok(0)) {
                        unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM) };
                        child.wait()?;
                        return Ok(130);
                    }
                }
            };
            let code = run().unwrap_or_else(|e| {
                eprintln!("sandbox: {e}");
                127
            });
            let _ = client.write_all(&[code as u8]);
        });
    }
    std::process::exit(0)
}

/// The variables and the command in the arguments of `sudo`, `pkexec`, `doas`.
fn asked_for(args: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    let (mut set, mut i, mut shell) = (Vec::new(), 0, false);
    while let Some(a) = args.get(i) {
        match a.as_str() {
            "--" => {
                i += 1;
                break;
            }
            "-u" | "-g" | "-U" | "-p" | "-C" | "-h" | "-r" | "-t" | "-T" | "-D" | "-R" | "--user" | "--group" | "--prompt" | "--chdir" => i += 1,
            "-s" | "-i" | "--shell" | "--login" => shell = true,
            a if a.starts_with('-') => {}
            a => match a.split_once('=') {
                Some((k, v)) if !k.is_empty() && !k.contains('/') => set.push((k.into(), v.into())),
                _ => break,
            },
        }
        i += 1;
    }
    let mut words = args.get(i..).unwrap_or_default().to_vec();
    if words.is_empty() && shell {
        words.push("/bin/sh".into());
    }
    (set, words)
}

/// Room for a message that carries three files.
#[repr(C, align(8))]
struct Parcel([u8; 64]);

/// `sendmsg`/`recvmsg` with one byte and that room.
fn parcel(room: &mut Parcel, byte: &mut [u8; 1], go: impl FnOnce(&mut libc::msghdr) -> isize) -> isize {
    let mut io = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
    // SAFETY: all zeros is a valid empty header; its parts outlive `go`.
    let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
    m.msg_iov = &mut io;
    m.msg_iovlen = 1;
    m.msg_control = room.0.as_mut_ptr().cast();
    m.msg_controllen = unsafe { libc::CMSG_SPACE(12) } as _;
    go(&mut m)
}

fn send_files(to: &std::os::unix::net::UnixStream, files: [RawFd; 3]) -> Result<()> {
    use std::os::fd::AsRawFd;
    let sent = parcel(&mut Parcel([0; 64]), &mut [0], |m| unsafe {
        let c = libc::CMSG_FIRSTHDR(m);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(12) as _;
        std::ptr::copy_nonoverlapping(files.as_ptr().cast(), libc::CMSG_DATA(c), 12);
        libc::sendmsg(to.as_raw_fd(), m, 0)
    });
    if sent == 1 { Ok(()) } else { Err(Error::last_os_error()) }
}

fn take_files(from: &std::os::unix::net::UnixStream) -> Vec<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let mut out = Vec::new();
    parcel(&mut Parcel([0; 64]), &mut [0], |m| unsafe {
        let n = libc::recvmsg(from.as_raw_fd(), m, libc::MSG_CMSG_CLOEXEC);
        let c = libc::CMSG_FIRSTHDR(m);
        if n > 0 && !c.is_null() && (*c).cmsg_type == libc::SCM_RIGHTS {
            for i in 0..((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4 {
                let fd = libc::CMSG_DATA(c).cast::<RawFd>().add(i).read_unaligned();
                out.push(std::os::fd::OwnedFd::from_raw_fd(fd));
            }
        }
        n
    });
    out
}

/// We were started as `sudo` inside: pass it on. `None`: we were not.
pub fn as_root() -> Option<i32> {
    use std::io::Read;
    let name = std::env::args_os().next()?;
    let name = Path::new(&name).file_name()?.to_str()?;
    if !SUDO.contains(&name) {
        return None;
    }
    let mut code = [1u8];
    match std::os::unix::net::UnixStream::connect(ROOT_SOCKET) {
        Ok(mut s) => send_files(&s, [0, 1, 2]).and_then(|_| s.read_exact(&mut code)).map_or(Some(1), |_| Some(code[0] as i32)),
        Err(e) => {
            eprintln!("{name}: {e}");
            Some(1)
        }
    }
}

/// Landlock: no abstract sockets and no signals to what is outside.
fn keep_apart() -> bool {
    // struct landlock_ruleset_attr { fs, net, scoped }
    let attr: [u64; 3] = [0, 0, 1 | 2];
    unsafe {
        let set = libc::syscall(444, attr.as_ptr(), std::mem::size_of_val(&attr), 0);
        set >= 0 && libc::syscall(446, set, 0) == 0 && libc::close(set as i32) == 0
    }
}

/// Does the kernel let us? (Some distributions switch it off.)
pub fn allowed() -> bool {
    let read = |p: &str| std::fs::read_to_string(p).ok().and_then(|t| t.trim().parse::<u64>().ok());
    read("/proc/sys/user/max_user_namespaces") != Some(0) && read("/proc/sys/kernel/unprivileged_userns_clone") != Some(0) && read("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") != Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sudo_is_understood() {
        let ask = |l: &str| asked_for(&l.split(' ').map(String::from).collect::<Vec<_>>());
        assert_eq!(ask("-n -u root pacman -S --noconfirm btop").1, ["pacman", "-S", "--noconfirm", "btop"]);
        assert_eq!(ask("A=1 -E -- env x"), (vec![("A".into(), "1".into())], vec!["env".into(), "x".into()]));
        assert_eq!(ask("-i").1, ["/bin/sh"]);
        assert!(ask("-v").1.is_empty());
    }
}
