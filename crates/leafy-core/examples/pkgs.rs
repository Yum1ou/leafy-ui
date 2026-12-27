//! What `pkgs` and `services` see on this system (changes nothing):
//! `cargo run -p leafy-core --example pkgs -- krita`.
use leafy_core::{pkgs, services};
use std::path::Path;

fn main() {
    let q = std::env::args().nth(1).unwrap_or_else(|| "krita".into());
    println!("init {:?}", services::init());
    let Some(k) = pkgs::kind() else { return println!("no package manager") };
    println!("{} · all {}", k.name(), k.all().len());
    println!("search {:?}", k.search(&q).into_iter().filter(|f| f.name == q).collect::<Vec<_>>());
    let inst = k.installed();
    let chosen = k.chosen();
    println!("installed {} {:?} · chosen {} ({} of them installed)", inst.len(), inst.first(), chosen.len(), inst.iter().filter(|p| chosen.contains(&p.0)).count());
    let up = k.updates();
    println!("updates {} {:?}", up.len(), up.iter().next());
    let sh = std::fs::canonicalize("/bin/sh").unwrap_or_default();
    let owner = k.owner(&sh).or_else(|| k.owner(Path::new("/bin/sh")));
    println!("owner of {} {owner:?} · its files {:?}", sh.display(), owner.as_deref().map(|o| k.files(o).into_iter().take(2).collect::<Vec<_>>()));
    println!("orphans {:?}", k.orphans());
    println!("install {:?}\nremove {:?}\nupgrade {:?}\ndownloads {:?}", k.install(&[&q]), k.remove(&[&q]), k.upgrade(), k.downloads());
}
