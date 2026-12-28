//! What the Minecraft launcher does behind its window: the game's files from
//! Mojang, Fabric, mods from Modrinth, Java, the Microsoft account, and the
//! command that starts it all. Everything shared by several setups (the game,
//! libraries, sounds, Java) is kept once.

use leafy_core::i18n::t;
use leafy_core::json::{parse, J};
use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const JAVA: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const FABRIC: &str = "https://meta.fabricmc.net/v2/versions/loader";
const MODRINTH: &str = "https://api.modrinth.com/v2";
/// Mods that make the game lighter and change nothing in it (Modrinth names).
/// Those not made for a version are left out.
pub const FASTER: [&str; 8] = ["fabric-api", "sodium", "lithium", "ferrite-core", "entityculling", "immediatelyfast", "modernfix", "dynamic-fps"];

pub type Res<T> = Result<T, String>;

/// How far the work is, for the window.
#[derive(Clone, Default)]
pub struct Say(Arc<Mutex<(String, f32)>>);

impl Say {
    pub fn set(&self, text: &str, part: f32) {
        if let Ok(mut s) = self.0.lock() {
            *s = (text.to_string(), part);
        }
    }
    pub fn get(&self) -> (String, f32) {
        self.0.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Beside LeafyUI's own folder, not in it: the worlds outlive LeafyUI.
pub fn home() -> PathBuf {
    leafy_core::paths::data_dir().with_file_name("leafy-craft")
}

fn text(url: &str) -> Res<String> {
    let out = leafy_core::update::curl(url).args(["--max-time", "60"]).stderr(Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(t("No answer from the network").into());
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn json(url: &str) -> Res<J> {
    parse(&text(url)?).ok_or_else(|| t("The answer made no sense").to_string())
}

fn str_of<'a>(j: &'a J, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(j, |j, k| j.get(k))?.str()
}

fn list<'a>(j: &'a J, k: &str) -> &'a [J] {
    j.get(k).and_then(|a| a.arr()).map_or(&[], |a| a.as_slice())
}

/// A name out of a file from the network never leads out of its folder.
fn inside(dir: &Path, name: &str) -> Res<PathBuf> {
    let ok = !name.is_empty() && Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_))) && !name.contains(['\n', '"', '\\']);
    if ok { Ok(dir.join(name)) } else { Err(format!("{}: {name}", t("Unsafe file name"))) }
}

// ---- downloads

struct Get {
    url: String,
    to: PathBuf,
    sha1: String,
}

/// Fetch what is not there yet, many at a time, and check it.
fn fetch(list: Vec<Get>, say: &Say, what: &str) -> Res<()> {
    let mut seen = HashSet::new();
    let list: Vec<Get> = list.into_iter().filter(|g| !g.to.exists() && seen.insert(g.to.clone())).collect();
    let all = list.len().max(1);
    let mut done = 0;
    say.set(what, 0.0);
    for part in list.chunks(400) {
        let mut asked = String::new();
        for g in part {
            if !g.url.starts_with("https://") || g.url.contains(['"', '\\', '\n']) {
                return Err(format!("{}: {}", t("Unsafe address"), g.url));
            }
            asked += &format!("url = \"{}\"\noutput = \"{}.part\"\n", g.url, g.to.display());
        }
        let mut c = Command::new("curl");
        c.args(["-sfL", "--proto", "=https", "--retry", "3", "--connect-timeout", "20", "-A", "leafy-app", "--create-dirs", "--parallel", "--parallel-max", "20", "-w", "%{url}\\n", "-K", "-"]);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("curl: {e}"))?;
        let mut pipe = child.stdin.take().ok_or("curl")?;
        let feed = std::thread::spawn(move || pipe.write_all(asked.as_bytes()));
        for _ in std::io::BufReader::new(child.stdout.take().ok_or("curl")?).lines() {
            done += 1;
            say.set(what, done.min(all) as f32 / all as f32);
        }
        let _ = (feed.join(), child.wait());
        check(part)?;
    }
    Ok(())
}

/// Files that are what they should be take their places.
fn check(part: &[Get]) -> Res<()> {
    let tmp = |g: &Get| PathBuf::from(format!("{}.part", g.to.display()));
    let out = Command::new("sha1sum").arg("--").args(part.iter().map(tmp)).stderr(Stdio::null()).output().map_err(|e| format!("sha1sum: {e}"))?;
    let sums: HashSet<(String, String)> = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.split_once("  ").map(|(a, b)| (a.to_string(), b.to_string()))).collect();
    let mut bad = None;
    for g in part {
        let p = tmp(g);
        let whole = if g.sha1.is_empty() { p.exists() } else { sums.contains(&(g.sha1.clone(), p.to_string_lossy().into_owned())) };
        if !whole || std::fs::rename(&p, &g.to).is_err() {
            let _ = std::fs::remove_file(&p);
            bad = g.to.file_name().map(|n| n.to_string_lossy().into_owned());
        }
    }
    bad.map_or(Ok(()), |b| Err(format!("{}: {b}", t("Could not download"))))
}

// ---- versions

#[derive(Clone)]
pub struct Version {
    pub id: String,
    pub release: bool,
    url: String,
}

pub fn versions() -> Res<Vec<Version>> {
    let j = json(MANIFEST)?;
    Ok(list(&j, "versions").iter().filter_map(|v| Some(Version { id: str_of(v, &["id"])?.into(), release: str_of(v, &["type"]) == Some("release"), url: str_of(v, &["url"])?.into() })).collect())
}

/// Do Mojang's rules let this in, here?
fn allowed(j: &J, demo: bool) -> bool {
    let rules = list(j, "rules");
    let mut yes = rules.is_empty();
    for r in rules {
        let os = r.get("os");
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else if cfg!(target_arch = "x86") { "x86" } else { "x86_64" };
        let here = os.and_then(|o| o.get("name")).and_then(|n| n.str()).is_none_or(|n| n == "linux") && os.and_then(|o| o.get("arch")).and_then(|n| n.str()).is_none_or(|n| n == arch) && os.and_then(|o| o.get("version")).is_none();
        let wanted = r.get("features").and_then(|f| f.obj()).is_none_or(|f| f.iter().all(|(k, v)| (k == "is_demo_user" && demo) == v.bool().unwrap_or(false)));
        if here && wanted {
            yes = str_of(r, &["action"]) == Some("allow");
        }
    }
    yes
}

/// `a.b:c:1.0[:classifier]` as a path in a Maven repository.
fn maven(name: &str) -> Option<String> {
    let p: Vec<&str> = name.split(':').collect();
    let (group, art, ver) = (p.first()?.replace('.', "/"), p.get(1)?, p.get(2)?);
    let more = p.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!("{group}/{art}/{ver}/{art}-{ver}{more}.jar"))
}

/// The library without its version: Fabric's own wins over the game's.
fn unversioned(name: &str) -> String {
    let p: Vec<&str> = name.split(':').collect();
    format!("{}:{}:{}", p.first().unwrap_or(&""), p.get(1).unwrap_or(&""), p.get(3).unwrap_or(&""))
}

struct Lib {
    key: String,
    get: Get,
    /// To be unpacked, not put on the class path.
    native: bool,
}

fn libraries(j: &J, root: &Path) -> Res<Vec<Lib>> {
    let mut out = Vec::new();
    for l in list(j, "libraries").iter().filter(|l| allowed(l, false)) {
        let name = str_of(l, &["name"]).unwrap_or_default();
        let mut add = |f: &J, native: bool| -> Res<()> {
            if let (Some(url), Some(path)) = (str_of(f, &["url"]), str_of(f, &["path"])) {
                let get = Get { url: url.into(), to: inside(root, path)?, sha1: str_of(f, &["sha1"]).unwrap_or_default().into() };
                out.push(Lib { key: unversioned(name) + if native { "!" } else { "" }, get, native });
            }
            Ok(())
        };
        if let Some(d) = l.get("downloads") {
            if let Some(f) = d.get("artifact") {
                add(f, false)?;
            }
            if let Some(f) = str_of(l, &["natives", "linux"]).and_then(|n| d.get("classifiers")?.get(&n.replace("${arch}", "64"))) {
                add(f, true)?;
            }
        } else if let (Some(base), Some(path)) = (str_of(l, &["url"]), maven(name)) {
            // Fabric lists its libraries the Maven way.
            let get = Get { url: format!("{}/{path}", base.trim_end_matches('/')), to: inside(root, &path)?, sha1: str_of(l, &["sha1"]).unwrap_or_default().into() };
            out.push(Lib { key: unversioned(name), get, native: false });
        }
    }
    Ok(out)
}

// ---- setups

/// One way to play: a version, with or without Fabric, its own mods and
/// worlds.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub name: String,
    pub version: String,
    /// The Fabric loader's version.
    pub fabric: Option<String>,
    /// MiB.
    pub mem: u32,
}

impl Setup {
    pub fn dir(&self) -> PathBuf {
        home().join("setups").join(&self.name)
    }
    pub fn save(&self) -> Res<()> {
        let text = format!("version {}\nfabric {}\nmem {}\n", self.version, self.fabric.as_deref().unwrap_or("-"), self.mem);
        std::fs::create_dir_all(self.dir()).map_err(|e| e.to_string())?;
        leafy_core::fsio::save(&self.dir().join("leafy.txt"), text.as_bytes()).map_err(|e| e.to_string())
    }
    fn read(name: &str, text: &str) -> Option<Setup> {
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).map(str::to_string);
        Some(Setup { name: name.into(), version: get("version")?, fabric: get("fabric").filter(|f| f != "-"), mem: get("mem").and_then(|m| m.parse().ok()).unwrap_or(2048) })
    }
    pub fn all() -> Vec<Setup> {
        let mut out: Vec<(std::time::SystemTime, Setup)> = std::fs::read_dir(home().join("setups"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let f = e.path().join("leafy.txt");
                let when = f.metadata().ok()?.modified().ok()?;
                Some((when, Setup::read(&e.file_name().to_string_lossy(), &std::fs::read_to_string(f).ok()?)?))
            })
            .collect();
        // Last played first.
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out.into_iter().map(|s| s.1).collect()
    }
}

/// The computer's memory, MiB.
pub fn all_mem() -> u32 {
    let kib = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| m.lines().next()?.split_whitespace().nth(1)?.parse::<u32>().ok()).unwrap_or(8 << 20);
    (kib / 1024).max(2048)
}

/// How much of it the game gets: a third, 2 to 4 GiB.
pub fn fitting_mem() -> u32 {
    (all_mem() / 3 / 256 * 256).clamp(2048, 4096)
}

pub fn create(v: &Version, fabric: bool, faster: bool, say: &Say) -> Res<Setup> {
    let loader = if fabric {
        say.set("Fabric", 0.0);
        let j = json(&format!("{FABRIC}/{}", v.id))?;
        let l = j.arr().and_then(|a| str_of(a.first()?, &["loader", "version"])).ok_or_else(|| t("Fabric is not made for this version yet").to_string())?;
        Some(l.to_string())
    } else {
        None
    };
    let name = if fabric { format!("Fabric {}", v.id) } else { v.id.clone() };
    inside(Path::new("/"), &name)?;
    let dir = leafy_core::fsio::free_copy_path(&home().join("setups"), &name);
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
    let s = Setup { name, version: v.id.clone(), fabric: loader, mem: fitting_mem() };
    let made = install(&s, Some(v), say).and_then(|_| {
        if fabric && faster {
            for m in FASTER {
                // One that has no version for this game is no reason to stop.
                let _ = add_mod(&s, m, say);
            }
        }
        s.save()
    });
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(s)
}

/// The description of the version, kept once read.
fn about(s: &Setup, v: Option<&Version>) -> Res<(J, Option<J>)> {
    let keep = |p: PathBuf, url: &dyn Fn() -> Res<String>| -> Res<J> {
        if let Some(j) = std::fs::read_to_string(&p).ok().and_then(|b| parse(&b)) {
            return Ok(j);
        }
        let body = text(&url()?)?;
        let j = parse(&body).ok_or_else(|| t("The answer made no sense").to_string())?;
        let _ = p.parent().map(std::fs::create_dir_all);
        leafy_core::fsio::save(&p, body.as_bytes()).map_err(|e| e.to_string())?;
        Ok(j)
    };
    let dir = home().join("versions");
    let game = keep(inside(&dir, &format!("{}.json", s.version))?, &|| match v {
        Some(v) => Ok(v.url.clone()),
        None => versions()?.into_iter().find(|v| v.id == s.version).map(|v| v.url).ok_or_else(|| t("There is no such version").to_string()),
    })?;
    let fabric = match &s.fabric {
        Some(l) => Some(keep(inside(&dir, &format!("fabric-{l}-{}.json", s.version))?, &|| Ok(format!("{FABRIC}/{}/{l}/profile/json", s.version)))?),
        None => None,
    };
    Ok((game, fabric))
}

/// Everything the setup needs, whatever of it is missing.
pub fn install(s: &Setup, v: Option<&Version>, say: &Say) -> Res<()> {
    say.set(t("Looking at the version"), 0.0);
    let (game, fabric) = about(s, v)?;
    let root = home();
    let mut gets: Vec<Get> = Vec::new();
    let mut natives = Vec::new();
    for l in libraries(&game, &root.join("libraries"))?.into_iter().chain(fabric.iter().flat_map(|f| libraries(f, &root.join("libraries")).unwrap_or_default())) {
        if l.native {
            natives.push(l.get.to.clone());
        }
        gets.push(l.get);
    }
    let client = game.get("downloads").and_then(|d| d.get("client")).ok_or_else(|| t("There is no such version").to_string())?;
    gets.push(Get { url: str_of(client, &["url"]).unwrap_or_default().into(), to: inside(&root.join("versions"), &format!("{}.jar", s.version))?, sha1: str_of(client, &["sha1"]).unwrap_or_default().into() });
    let index = game.get("assetIndex").ok_or("assetIndex")?;
    let index_file = inside(&root.join("assets/indexes"), &format!("{}.json", str_of(index, &["id"]).unwrap_or("legacy")))?;
    gets.push(Get { url: str_of(index, &["url"]).unwrap_or_default().into(), to: index_file.clone(), sha1: str_of(index, &["sha1"]).unwrap_or_default().into() });
    fetch(gets, say, t("The game"))?;

    // Old versions want their native libraries unpacked.
    let to = root.join("natives").join(&s.version);
    let _ = std::fs::create_dir_all(&to);
    for jar in natives {
        let z = std::fs::read(&jar).unwrap_or_default();
        for e in crate::raster::zip_index(&z).unwrap_or_default().iter().filter(|e| e.name.ends_with(".so") && !e.name.contains('/')) {
            if let (Ok(p), Some(b)) = (inside(&to, &e.name), crate::raster::unzip(&z, &e.name)) {
                if !p.exists() {
                    let _ = std::fs::write(p, b);
                }
            }
        }
    }

    let sounds = std::fs::read_to_string(&index_file).ok().and_then(|b| parse(&b)).ok_or_else(|| t("The answer made no sense").to_string())?;
    let mut gets = Vec::new();
    for (_, o) in sounds.get("objects").and_then(|o| o.obj()).into_iter().flatten() {
        if let Some(h) = str_of(o, &["hash"]).filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
            gets.push(Get { url: format!("https://resources.download.minecraft.net/{}/{h}", &h[..2]), to: root.join("assets/objects").join(&h[..2]).join(h), sha1: h.into() });
        }
    }
    fetch(gets, say, t("Sounds and pictures"))?;
    java(&game, say)?;
    std::fs::create_dir_all(s.dir().join("mods")).map_err(|e| e.to_string())
}

// ---- Java

fn major(java: &Path) -> Option<u32> {
    let out = Command::new(java).arg("-version").stdout(Stdio::null()).stderr(Stdio::piped()).output().ok()?;
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    let v = said.split('"').nth(1)?;
    let mut n = v.split(['.', '-', '+']).filter_map(|p| p.parse::<u32>().ok());
    match n.next()? {
        1 => n.next(),
        n => Some(n),
    }
}

/// A Java this version runs on: the system's when it is the right one (the
/// only way with musl), else Mojang's own.
fn java(game: &J, say: &Say) -> Res<PathBuf> {
    let want = game.get("javaVersion").and_then(|j| j.get("majorVersion")).and_then(|m| m.num()).unwrap_or(8.0) as u32;
    let kind = str_of(game, &["javaVersion", "component"]).unwrap_or("jre-legacy").to_string();
    let ours = inside(&home().join("java"), &kind)?;
    if ours.join("whole").exists() {
        return Ok(ours.join("bin/java"));
    }
    let mut there: Vec<PathBuf> = std::fs::read_dir("/usr/lib/jvm").into_iter().flatten().flatten().map(|e| e.path().join("bin/java")).collect();
    there.sort();
    there.insert(0, "java".into());
    // Old games do not run on a new Java.
    if let Some(j) = there.into_iter().find(|j| major(j).is_some_and(|m| m == want || (want >= 17 && m > want))) {
        return Ok(j);
    }
    if !cfg!(target_arch = "x86_64") || !Path::new("/lib64/ld-linux-x86-64.so.2").exists() {
        return Err(format!("{} {want}", t("Install Java from your system's packages, version")));
    }
    say.set("Java", 0.0);
    let all = json(JAVA)?;
    let url = all.get("linux").and_then(|l| l.get(&kind)?.arr()?.first()).and_then(|k| str_of(k, &["manifest", "url"])).ok_or("Java")?.to_string();
    let files = json(&url)?;
    let files = files.get("files").and_then(|f| f.obj()).ok_or("Java")?;
    let (mut gets, mut run, mut links) = (Vec::new(), Vec::new(), Vec::new());
    for (name, f) in files {
        let to = inside(&ours, name)?;
        match str_of(f, &["type"]) {
            Some("file") => {
                gets.push(Get { url: str_of(f, &["downloads", "raw", "url"]).unwrap_or_default().into(), to: to.clone(), sha1: str_of(f, &["downloads", "raw", "sha1"]).unwrap_or_default().into() });
                if f.get("executable").and_then(|e| e.bool()) == Some(true) {
                    run.push(to);
                }
            }
            Some("link") => links.extend(str_of(f, &["target"]).filter(|x| !x.starts_with('/')).map(|x| (to, x.to_string()))),
            _ => {}
        }
    }
    fetch(gets, say, "Java")?;
    for p in run {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
    }
    for (p, target) in links {
        let _ = p.parent().map(std::fs::create_dir_all);
        let _ = std::os::unix::fs::symlink(target, p);
    }
    std::fs::write(ours.join("whole"), "").map_err(|e| e.to_string())?;
    Ok(ours.join("bin/java"))
}

// ---- mods

#[derive(Clone)]
pub struct Found {
    pub slug: String,
    pub title: String,
    pub about: String,
}

fn asked(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn search(words: &str, version: &str) -> Res<Vec<Found>> {
    let facets = format!("[[\"categories:fabric\"],[\"versions:{version}\"],[\"project_type:mod\"]]");
    let j = json(&format!("{MODRINTH}/search?limit=30&query={}&facets={}", asked(words), asked(&facets)))?;
    Ok(list(&j, "hits").iter().filter_map(|h| Some(Found { slug: str_of(h, &["slug"])?.into(), title: str_of(h, &["title"])?.into(), about: str_of(h, &["description"]).unwrap_or_default().replace('\n', " ") })).collect())
}

/// A mod and what it cannot do without.
pub fn add_mod(s: &Setup, name: &str, say: &Say) -> Res<()> {
    let (mut todo, mut seen) = (vec![name.to_string()], HashSet::new());
    let mut gets = Vec::new();
    while let Some(m) = todo.pop() {
        if !seen.insert(m.clone()) || seen.len() > 40 {
            continue;
        }
        say.set(&m, 0.0);
        let j = json(&format!("{MODRINTH}/project/{}/version?loaders={}&game_versions={}", asked(&m), asked("[\"fabric\"]"), asked(&format!("[\"{}\"]", s.version))))?;
        let Some(v) = j.arr().and_then(|a| a.first()) else {
            if m == name {
                return Err(format!("{}: {name}", t("Not made for this version")));
            }
            continue;
        };
        // Everything it needs may come with a version of its own named: any
        // that fits the game will do. By its number, it may have come before.
        seen.extend(str_of(v, &["project_id"]).map(str::to_string));
        for d in list(v, "dependencies").iter().filter(|d| str_of(d, &["dependency_type"]) == Some("required")) {
            todo.extend(str_of(d, &["project_id"]).map(str::to_string));
        }
        let files = list(v, "files");
        if let Some(f) = files.iter().find(|f| f.get("primary").and_then(|p| p.bool()) == Some(true)).or(files.first()) {
            let file = str_of(f, &["filename"]).filter(|n| n.ends_with(".jar")).ok_or_else(|| t("Not made for this version").to_string())?;
            let to = inside(&s.dir().join("mods"), file)?;
            if !to.with_extension("jar.off").exists() {
                gets.push(Get { url: str_of(f, &["url"]).unwrap_or_default().into(), to, sha1: str_of(f, &["hashes", "sha1"]).unwrap_or_default().into() });
            }
        }
    }
    fetch(gets, say, name)
}

/// (file, turned on), by name.
pub fn mods(s: &Setup) -> Vec<(PathBuf, bool)> {
    let mut out: Vec<(PathBuf, bool)> = std::fs::read_dir(s.dir().join("mods"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.ends_with(".jar") || n.ends_with(".jar.off")).then(|| (e.path(), n.ends_with(".jar")))
        })
        .collect();
    out.sort_by_key(|m| m.0.to_string_lossy().to_lowercase());
    out
}

pub fn switch(file: &Path, on: bool) {
    let n = file.to_string_lossy();
    let _ = std::fs::rename(file, if on { n.trim_end_matches(".off").to_string() } else { format!("{n}.off") });
}

// ---- the account

/// Signed in with Microsoft. `None` plays the demo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub name: String,
    id: String,
    token: String,
    refresh: String,
    /// Unix time the token ends.
    until: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The number Microsoft gave this program. Mojang lets programs in one by
/// one, so there is none built in yet: it is read from this file.
pub fn client() -> Option<String> {
    let id = std::fs::read_to_string(home().join("client-id")).ok()?.trim().to_string();
    (id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then_some(id)
}

pub fn set_client(id: &str) -> bool {
    let _ = std::fs::create_dir_all(home());
    leafy_core::fsio::save(&home().join("client-id"), id.trim().as_bytes()).is_ok() && client().is_some()
}

impl Account {
    pub fn read() -> Option<Account> {
        let j = parse(&std::fs::read_to_string(home().join("account")).ok()?)?;
        let s = |k| str_of(&j, &[k]).map(str::to_string);
        Some(Account { name: s("name")?, id: s("id")?, token: s("token")?, refresh: s("refresh")?, until: j.get("until")?.num()? as u64 })
    }
    fn save(&self) -> Res<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let j = J::obj_from([("name", J::s(&*self.name)), ("id", J::s(&*self.id)), ("token", J::s(&*self.token)), ("refresh", J::s(&*self.refresh)), ("until", J::Num(self.until as f64))]);
        let _ = std::fs::create_dir_all(home());
        let tmp = home().join("account.new");
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(j.to_json().as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, home().join("account")).map_err(|e| e.to_string())
    }
    pub fn forget() {
        let _ = std::fs::remove_file(home().join("account"));
    }
}

/// Ask with a body, or a pass: neither is seen in the list of processes.
fn ask(url: &str, kind: &str, body: Option<String>, pass: Option<&str>) -> Res<J> {
    let quoted = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut c = format!("url = \"{url}\"\nheader = \"Accept: application/json\"\n");
    if let Some(b) = body {
        c += &format!("header = \"Content-Type: {kind}\"\ndata-raw = \"{}\"\n", quoted(&b));
    }
    if let Some(p) = pass {
        c += &format!("header = \"Authorization: Bearer {}\"\n", quoted(p));
    }
    let mut child = Command::new("curl").args(["-sS", "--proto", "=https", "--max-time", "30", "-A", "leafy-app", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("curl: {e}"))?;
    if let Some(mut p) = child.stdin.take() {
        let _ = p.write_all(c.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    parse(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| t("No answer from the network").to_string())
}

const LOGIN: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const FORM: &str = "application/x-www-form-urlencoded";

/// A code to type on Microsoft's page, then waiting for it to be typed.
pub fn sign_in(say: &Say) -> Res<Account> {
    let id = client().ok_or("client-id")?;
    let j = ask(&format!("{LOGIN}/devicecode"), FORM, Some(format!("client_id={id}&scope=XboxLive.signin%20offline_access")), None)?;
    let (code, device) = (str_of(&j, &["user_code"]), str_of(&j, &["device_code"]));
    let (Some(code), Some(device)) = (code, device) else { return Err(str_of(&j, &["error_description"]).unwrap_or("Microsoft").lines().next().unwrap_or_default().into()) };
    let every = j.get("interval").and_then(|n| n.num()).unwrap_or(5.0).clamp(1.0, 30.0) as u64;
    let end = now() + j.get("expires_in").and_then(|n| n.num()).unwrap_or(900.0) as u64;
    say.set(code, -1.0);
    while now() < end {
        std::thread::sleep(std::time::Duration::from_secs(every));
        let j = ask(&format!("{LOGIN}/token"), FORM, Some(format!("grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id={id}&device_code={}", asked(device))), None)?;
        if str_of(&j, &["access_token"]).is_some() {
            return enter(&j);
        }
        if !matches!(str_of(&j, &["error"]), Some("authorization_pending" | "slow_down")) {
            break;
        }
    }
    Err(t("Signing in was not finished").into())
}

/// From Microsoft through Xbox to the game.
fn enter(ms: &J) -> Res<Account> {
    const JSON: &str = "application/json";
    let refused = || t("The account was refused. Does it have Minecraft?").to_string();
    let (token, refresh) = (str_of(ms, &["access_token"]).unwrap_or_default(), str_of(ms, &["refresh_token"]).unwrap_or_default());
    let body = J::obj_from([
        ("Properties", J::obj_from([("AuthMethod", J::s("RPS")), ("SiteName", J::s("user.auth.xboxlive.com")), ("RpsTicket", J::s(format!("d={token}")))])),
        ("RelyingParty", J::s("http://auth.xboxlive.com")),
        ("TokenType", J::s("JWT")),
    ]);
    let x = ask("https://user.auth.xboxlive.com/user/authenticate", JSON, Some(body.to_json()), None)?;
    let body = J::obj_from([
        ("Properties", J::obj_from([("SandboxId", J::s("RETAIL")), ("UserTokens", J::Arr(vec![J::s(str_of(&x, &["Token"]).ok_or_else(refused)?)]))])),
        ("RelyingParty", J::s("rp://api.minecraftservices.com/")),
        ("TokenType", J::s("JWT")),
    ]);
    let x = ask("https://xsts.auth.xboxlive.com/xsts/authorize", JSON, Some(body.to_json()), None)?;
    let user = x.get("DisplayClaims").and_then(|d| str_of(d.get("xui")?.arr()?.first()?, &["uhs"])).ok_or_else(refused)?;
    let pass = format!("XBL3.0 x={user};{}", str_of(&x, &["Token"]).ok_or_else(refused)?);
    let m = ask("https://api.minecraftservices.com/authentication/login_with_xbox", JSON, Some(J::obj_from([("identityToken", J::s(pass))]).to_json()), None)?;
    let token = str_of(&m, &["access_token"]).ok_or_else(|| t("Mojang has not let this program in yet (the application number)").to_string())?;
    let p = ask("https://api.minecraftservices.com/minecraft/profile", JSON, None, Some(token))?;
    let (Some(id), Some(name)) = (str_of(&p, &["id"]), str_of(&p, &["name"])) else { return Err(refused()) };
    let a = Account { name: name.into(), id: id.into(), token: token.into(), refresh: refresh.into(), until: now() + m.get("expires_in").and_then(|n| n.num()).unwrap_or(3600.0) as u64 };
    a.save()?;
    Ok(a)
}

/// A pass that has ended is renewed; without a network the old one still
/// opens one's own worlds.
fn renewed(a: Account) -> Account {
    if a.until > now() + 300 {
        return a;
    }
    let new = client().and_then(|id| ask(&format!("{LOGIN}/token"), FORM, Some(format!("grant_type=refresh_token&client_id={id}&refresh_token={}&scope=XboxLive.signin%20offline_access", asked(&a.refresh))), None).ok());
    new.and_then(|j| enter(&j).ok()).unwrap_or(a)
}

// ---- playing

/// The arguments of `java`, all of them.
fn command(s: &Setup, game: &J, fabric: Option<&J>, who: Option<&Account>) -> Res<Vec<String>> {
    let root = home();
    let mut libs = fabric.map(|f| libraries(f, &root.join("libraries"))).transpose()?.unwrap_or_default();
    libs.extend(libraries(game, &root.join("libraries"))?);
    let mut seen = HashSet::new();
    let mut path: Vec<String> = libs.iter().filter(|l| !l.native && seen.insert(l.key.clone())).map(|l| l.get.to.to_string_lossy().into_owned()).collect();
    path.push(root.join("versions").join(format!("{}.jar", s.version)).to_string_lossy().into_owned());
    let nobody = Account { name: "Player".into(), id: "0".repeat(32), token: "0".into(), ..Default::default() };
    let a = who.unwrap_or(&nobody);
    let natives = root.join("natives").join(&s.version).to_string_lossy().into_owned();
    let vars: Vec<(&str, String)> = vec![
        ("auth_player_name", a.name.clone()),
        ("version_name", s.version.clone()),
        ("game_directory", s.dir().to_string_lossy().into_owned()),
        ("assets_root", root.join("assets").to_string_lossy().into_owned()),
        ("game_assets", root.join("assets").to_string_lossy().into_owned()),
        ("assets_index_name", str_of(game, &["assetIndex", "id"]).unwrap_or("legacy").into()),
        ("auth_uuid", a.id.clone()),
        ("auth_access_token", a.token.clone()),
        ("auth_session", format!("token:{}:{}", a.token, a.id)),
        ("clientid", String::new()),
        ("auth_xuid", String::new()),
        ("user_properties", "{}".into()),
        ("user_type", "msa".into()),
        ("version_type", "release".into()),
        ("natives_directory", natives.clone()),
        ("launcher_name", "leafy".into()),
        ("launcher_version", "1".into()),
        ("classpath", path.join(":")),
        ("classpath_separator", ":".into()),
        ("library_directory", root.join("libraries").to_string_lossy().into_owned()),
    ];
    let fill = |x: &str| vars.iter().fold(x.to_string(), |x, (k, v)| x.replace(&format!("${{{k}}}"), v));
    let args = |j: &J, k: &str| -> Vec<String> {
        let mut out = Vec::new();
        for a in j.get("arguments").and_then(|a| a.get(k)?.arr()).into_iter().flatten() {
            match (a, a.get("value")) {
                (J::Str(x), _) => out.push(fill(x)),
                (_, Some(J::Str(x))) if allowed(a, who.is_none()) => out.push(fill(x)),
                (_, Some(J::Arr(l))) if allowed(a, who.is_none()) => out.extend(l.iter().filter_map(|x| x.str()).map(&fill)),
                _ => {}
            }
        }
        out
    };
    // It starts small, and gives memory back while nothing happens.
    let mut out: Vec<String> = vec![format!("-Xmx{}m", s.mem), "-Xms256m".into(), "-XX:+UseG1GC".into(), "-XX:+UseStringDeduplication".into(), "-XX:MaxGCPauseMillis=50".into()];
    if game.get("javaVersion").and_then(|j| j.get("majorVersion")).and_then(|m| m.num()).unwrap_or(8.0) >= 17.0 {
        out.push("-XX:G1PeriodicGCInterval=60000".into());
    }
    let jvm = args(game, "jvm");
    if jvm.is_empty() {
        out.extend([format!("-Djava.library.path={natives}"), "-cp".into(), path.join(":")]);
    }
    out.extend(jvm);
    out.extend(fabric.map(|f| args(f, "jvm")).unwrap_or_default());
    out.push(fabric.and_then(|f| str_of(f, &["mainClass"])).or(str_of(game, &["mainClass"])).ok_or("mainClass")?.into());
    match str_of(game, &["minecraftArguments"]) {
        Some(old) => {
            out.extend(old.split_whitespace().map(&fill));
            out.extend(who.is_none().then(|| "--demo".to_string()));
        }
        None => out.extend(args(game, "game")),
    }
    out.extend(fabric.map(|f| args(f, "game")).unwrap_or_default());
    Ok(out)
}

/// Get what is missing and start the game.
pub fn play(s: &Setup, who: Option<Account>, say: &Say) -> Res<Child> {
    install(s, None, say)?;
    let (game, fabric) = about(s, None)?;
    let who = who.map(renewed);
    let java = java(&game, say)?;
    let args = command(s, &game, fabric.as_ref(), who.as_ref())?;
    let log = std::fs::File::create(s.dir().join("leafy-output.log")).map_err(|e| e.to_string())?;
    let _ = s.save();
    say.set(t("Starting the game"), 1.0);
    Command::new(java).args(args).current_dir(s.dir()).stdin(Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log).spawn().map_err(|e| format!("Java: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_names_and_paths() {
        let r = |s: &str| parse(s).unwrap();
        assert!(allowed(&r("{}"), false));
        assert!(!allowed(&r(r#"{"rules":[{"action":"allow","os":{"name":"osx"}}]}"#), false));
        assert!(allowed(&r(r#"{"rules":[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]}"#), false));
        let demo = r(r#"{"rules":[{"action":"allow","features":{"is_demo_user":true}}]}"#);
        assert!(allowed(&demo, true) && !allowed(&demo, false));
        assert!(!allowed(&r(r#"{"rules":[{"action":"allow","features":{"has_custom_resolution":true}}]}"#), true));
        assert_eq!(maven("org.ow2.asm:asm:9.10.1").as_deref(), Some("org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"));
        assert_eq!(maven("a.b:c:1:natives-linux").as_deref(), Some("a/b/c/1/c-1-natives-linux.jar"));
        assert!(inside(Path::new("/x"), "a/b.jar").is_ok());
        for bad in ["../b", "/etc/passwd", "", "a/../../b", "a\nurl = x"] {
            assert!(inside(Path::new("/x"), bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_command_has_the_right_parts_in_the_right_order() {
        let game = parse(r#"{"assetIndex":{"id":"17"},"mainClass":"net.Main","javaVersion":{"majorVersion":21},
            "libraries":[{"name":"org.ow2.asm:asm:9.0","downloads":{"artifact":{"path":"asm-old.jar","url":"https://a/x"}}},{"name":"g:h:1","downloads":{"artifact":{"path":"h.jar","url":"https://a/h"}}}],
            "arguments":{"jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}"],"game":["--username","${auth_player_name}",{"rules":[{"action":"allow","features":{"is_demo_user":true}}],"value":"--demo"}]}}"#).unwrap();
        let fabric = parse(r#"{"mainClass":"knot.Client","libraries":[{"name":"org.ow2.asm:asm:9.10","url":"https://maven.fabricmc.net/"}],"arguments":{"jvm":["-DF=1"],"game":[]}}"#).unwrap();
        let s = Setup { name: "x".into(), version: "1.21.1".into(), fabric: Some("0.20".into()), mem: 2048 };
        let c = command(&s, &game, Some(&fabric), None).unwrap();
        let cp = &c[c.iter().position(|a| a == "-cp").unwrap() + 1];
        assert!(cp.contains("asm-9.10.jar") && !cp.contains("asm-old") && cp.contains("h.jar") && cp.ends_with("1.21.1.jar"), "{cp}");
        let at = |x: &str| c.iter().position(|a| a == x).unwrap();
        assert!(at("-DF=1") < at("knot.Client") && at("knot.Client") < at("--username") && c.last().unwrap() == "--demo" && c[0] == "-Xmx2048m");
        let who = Account { name: "Ala".into(), ..Default::default() };
        let c = command(&s, &game, None, Some(&who)).unwrap();
        assert!(c.contains(&"Ala".to_string()) && c.contains(&"net.Main".to_string()) && !c.contains(&"--demo".to_string()));
        assert_eq!(Setup::read("x", "version 1.21.1\nfabric 0.20\nmem 2048\n"), Some(s));
    }

    /// Really downloads into `$LEAFY_CRAFT` (about 1 GB with sounds).
    #[test]
    #[ignore]
    fn a_real_version_is_put_together() {
        let say = Say::default();
        let v = versions().unwrap();
        let v = v.iter().find(|v| v.id == "1.21.1").unwrap();
        let s = create(v, true, true, &say).unwrap();
        println!("{s:?} {:?}", mods(&s));
        println!("{} found", search("zoom", "1.21.1").unwrap().len());
    }
}
