//! `leafy-app get NAME…` / `drop NAME…`: an app LeafyUI does not come with
//! (`leafy_core::extras`), compiled here from the sources on GitHub. Only
//! `curl`, `tar` and `cargo` are needed; the Store shows what it prints.

use leafy_core::update::{self, curl, REPO};
use leafy_core::{extras, fsio, i18n::t, paths};
use std::io::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Sources and what the compiler leaves behind; gone after the Store closes.
pub fn work_dir() -> PathBuf {
    paths::cache_dir().join("build")
}

/// Compiling needs these.
pub fn missing_tools() -> bool {
    !(crate::kit::has("cargo") && crate::kit::has("cc") && crate::kit::has("curl"))
}

/// The newest commit, "" when GitHub is silent.
pub fn newest() -> String {
    leafy_core::update::newest().map(|v| v.commit).unwrap_or_default()
}

fn run(c: &mut Command) -> Result<()> {
    match c.status()? {
        s if s.success() => Ok(()),
        s => Err(Error::other(format!("{}: {s}", c.get_program().to_string_lossy()))),
    }
}

/// The sources: a folder and the commit they are.
fn sources() -> Result<(PathBuf, String)> {
    // For trying out changes: a folder on this computer.
    if let Some(dir) = std::env::var_os("LEAFY_SOURCE") {
        return Ok((dir.into(), String::new()));
    }
    let (work, sha) = (work_dir(), newest());
    let (src, mark) = (work.join("src"), work.join("src.version"));
    if !sha.is_empty() && src.join("Cargo.toml").exists() && std::fs::read_to_string(&mark).is_ok_and(|m| m == sha) {
        return Ok((src, sha));
    }
    println!("{} github.com/{REPO}", t("Downloading"));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_file(&mark);
    std::fs::create_dir_all(&src)?;
    let pack = work.join("src.tar.gz");
    let what = if sha.is_empty() { "HEAD" } else { &sha };
    run(curl(&format!("https://codeload.github.com/{REPO}/tar.gz/{what}")).arg("-o").arg(&pack))?;
    run(Command::new("tar").arg("-xzf").arg(&pack).args(["--strip-components=1", "--no-same-owner", "-C"]).arg(&src))?;
    let _ = std::fs::remove_file(&pack);
    std::fs::write(&mark, &sha)?;
    Ok((src, sha))
}

fn build(name: &str, src: &Path, sha: &str) -> Result<()> {
    std::fs::create_dir_all(extras::dir())?;
    let to = extras::file(name);
    let part = to.with_extension("part");
    if name == "game" {
        // The shell draws it itself: nothing to compile.
        std::fs::write(&part, "")?;
    } else {
        println!("{} {name}…", t("Compiling"));
        // Beside what an update of LeafyUI has just compiled.
        let target = if src.starts_with(work_dir()) { src.join("target") } else { work_dir().join("target") };
        run(Command::new("cargo")
            .args(["build", "--release", "--locked", "-p", "leafy-appwin", "--no-default-features", "--features", name])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_TERM_COLOR", "never")
            .current_dir(src))?;
        std::fs::copy(target.join("release/leafy-app"), &part)?;
    }
    std::fs::rename(&part, &to)?;
    fsio::save(&extras::dir().join(format!("leafy-{name}.version")), sha.as_bytes())?;
    // For the start menus of other desktops, and "open with".
    if let Ok(text) = std::fs::read(src.join(format!("assets/leafy-{name}.desktop"))) {
        std::fs::create_dir_all(extras::entry(name).parent().unwrap_or(Path::new("/")))?;
        fsio::save(&extras::entry(name), &text)?;
    }
    Ok(())
}

pub fn get(names: &[String]) -> Result<()> {
    if let Some(n) = names.iter().find(|n| extras::info(n).is_none()) {
        return Err(Error::other(format!("no such app: {n}")));
    }
    let mut build_these = Vec::new();
    for n in names {
        let back = extras::removed(n);
        if back {
            // Only the note that it was taken out.
            std::fs::remove_file(extras::entry(n))?;
        }
        if !extras::inside(n) || (!back && extras::file(n).exists()) {
            build_these.push(n);
        } else {
            println!("{} {}", t("Installed:"), extras::info(n).map_or(n.as_str(), |e| t(e.1)));
        }
    }
    if build_these.is_empty() {
        return Ok(());
    }
    let (src, sha) = sources()?;
    for n in build_these {
        build(n, &src, &sha)?;
        println!("{} {}", t("Installed:"), extras::info(n).map_or(n.as_str(), |e| t(e.1)));
    }
    if std::env::var_os("LEAFY_KEEP_BUILD").is_none() {
        clean();
    }
    Ok(())
}

/// `leafy-app update`: LeafyUI itself, by its own installer, then the apps
/// it did not come with. Only putting the files in place asks for a password.
pub fn update() -> Result<()> {
    let prefix = update::prefix().ok_or_else(|| Error::other("not an installed LeafyUI"))?;
    let (src, sha) = sources()?;
    let new = update::newest().filter(|v| v.commit == sha).unwrap_or_default();
    println!("{} LeafyUI…", t("Compiling"));
    let script = src.join("install.sh");
    // Everything was built in: it stays so.
    let all: &[&str] = if cfg!(feature = "studio") { &["--all-apps"] } else { &[] };
    run(Command::new("sh").arg(&script).args(["--no-deps", "--yes", "--build-only"]).args(all).env("CARGO_TERM_COLOR", "never").env_remove("CARGO_TARGET_DIR").current_dir(&src))?;
    let own = std::fs::metadata(prefix.join("bin")).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) != 0);
    let mut put = Command::new(if own { "sh" } else { "pkexec" });
    if own {
        put.arg(&script).arg("--user");
    } else {
        put.arg("sh").arg(&script);
    }
    let version = format!("{} {}", if new.commit.is_empty() { "unknown" } else { &new.commit }, if new.date.is_empty() { "-" } else { &new.date });
    if !new.commit.is_empty() {
        put.args(["--version", &version]);
    }
    run(put.args(["--no-deps", "--yes", "--install-only"]).args(all).arg("--prefix").arg(&prefix))?;
    let mine: Vec<String> = extras::EXTRAS.iter().map(|e| e.0).filter(|n| extras::file(n).exists()).map(str::to_string).collect();
    for n in &mine {
        build(n, &src, &sha)?;
    }
    if std::env::var_os("LEAFY_KEEP_BUILD").is_none() {
        clean();
    }
    println!("{}", t("LeafyUI is updated. Log out and in to use it."));
    Ok(())
}

pub fn drop_apps(names: &[String]) -> Result<()> {
    for n in names.iter().filter(|n| extras::info(n).is_some()) {
        for f in [extras::file(n), extras::dir().join(format!("leafy-{n}.version")), extras::entry(n)] {
            if f.exists() {
                std::fs::remove_file(&f)?;
            }
        }
        // Compiled into the program everybody shares: out of the menus and
        // the "open with" lists, back at once when wanted.
        if extras::inside(n) {
            let at = extras::entry(n);
            std::fs::create_dir_all(at.parent().unwrap_or(Path::new("/")))?;
            fsio::save(&at, format!("[Desktop Entry]\nType=Application\nName=leafy-{n}\nExec=true\nHidden=true\n").as_bytes())?;
        }
    }
    Ok(())
}

/// The compiler's leavings take hundreds of megabytes.
pub fn clean() {
    let _ = std::fs::remove_dir_all(work_dir());
}
