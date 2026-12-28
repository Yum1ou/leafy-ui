//! `leafy-app` — LeafyUI's own apps as ordinary Wayland windows.
//!
//!   leafy-app files [DIR]
//!
//! One small process per open app; the compositor gives it the same title
//! bar, animations and blur as any other window.

mod ai;
mod app;
mod auto;
mod calc;
mod clock;
mod craft;
mod fx;
mod cut;
mod draw;
mod fetch;
mod files;
mod gadgets;
mod gallery;
mod chess;
mod dino;
mod gate;
mod shape;
mod sheet;
mod docs;
mod write;
mod canvas;
mod board;
mod svg;
mod pptx;
mod pdfout;
mod pdfin;
mod cells;
mod office;
mod get;
mod games;
mod glide;
mod host;
mod grab;
mod cast;
mod jail;
mod keys;
mod kit;
mod mine;
mod monitor;
mod music;
mod notes;
mod pick;
mod raster;
mod record;
mod sandbox;
mod settings;
mod store;
mod beat;
mod studio;
mod syntax;
mod textedit;
mod ui;
mod video;
mod walls;

const USAGE: &str = "\
leafy-app — LeafyUI apps

  leafy-app files [DIR]   file manager
  leafy-app notes [FILE…] notes, and an editor for any text file
  leafy-app tasks         the same app on its Tasks tab
  leafy-app calc [sci|conv]  calculator and unit converter
  leafy-app settings [PAGE]  settings (appearance, display, sound…)
  leafy-app music         music library and player
  leafy-app gallery [FILE|DIR]  photos and films
  leafy-app draw [FILE]   sketchbook with layers
  leafy-app edit [FILE]   picture editor
  leafy-app video [FILE…] film downloads and converter
  leafy-app store [FILE]  apps: install, update, remove
  leafy-app store remove ID  remove the app with this desktop id
  leafy-app web NAME URL  a web page in its own window
  leafy-app monitor       task manager: processor, memory, network, disks
  leafy-app picker [#HEX] codes of a colour
  leafy-app clicker       auto clicker and macros
  leafy-app clock [TAB]   alarm timer pomodoro stopwatch world
  leafy-app fx            sound effects: equalizer, bass, stereo width, overlap
  leafy-app cut [FILE…]   film editor
  leafy-app record [VERB] recorder and streamer; VERB drives the open one:
                          start stop toggle pause save shot mic stream replay 'scene 2'
  leafy-app studio [FILE] Beat Studio (sequencer)
  leafy-app fetch [ARG…]  fastfetch with the leaf
  leafy-app walls         wallpapers
  leafy-app cookie        cookie clicker
  leafy-app sandbox [FILE…]  a throw-away desktop in a window
  leafy-app aim           aim trainer
  leafy-app pdf [FILE]    a PDF: read, sign, put its pages in order
  leafy-app show [FILE]   slides (.pptx)
  leafy-app animate [FILE] drawing frame by frame, with onion skins
  leafy-app vector [FILE] a drawing of shapes (.svg)
  leafy-app write [FILE]  a document (.docx, .md, .txt)
  leafy-app sheet [FILE]  a spreadsheet (.xlsx, .csv)
  leafy-app craft         a light Minecraft launcher
  leafy-app chess         chess
  leafy-app dino          the running dinosaur
  leafy-app auto          automations (in Settings)
  leafy-app keys          shortcuts and keys (in Settings)
  leafy-app list          which of the extra apps are built in
  leafy-app get NAME…     compile an extra app from GitHub
  leafy-app drop NAME…    remove it
  leafy-app update        a newer LeafyUI from GitHub
";

fn main() {
    if let Some(code) = jail::as_root() {
        std::process::exit(code);
    }
    leafy_core::mem::lean();
    leafy_apps::files::share_clipboard();
    leafy_core::i18n::init_from_env();
    // Before anything is made: some windows keep the texts they start with.
    if let Ok(c) = leafy_core::config::Config::load(&leafy_core::paths::config_file()) {
        leafy_core::i18n::set(leafy_core::i18n::resolve(&c.theme.language));
    }
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_default();
    let app: Box<dyn app::App> = match name.as_str() {
        "files" if cfg!(feature = "base") => Box::new(files::Files::new(args.next().map(std::path::PathBuf::from))),
        "notes" | "tasks" if cfg!(feature = "base") => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let files: Vec<std::path::PathBuf> = args.by_ref().map(|a| cwd.join(a)).collect();
            // One window for every launch: hand files to a running one.
            let mut lines: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            if name == "tasks" {
                lines.push("tasks".into());
            } else if lines.is_empty() {
                lines.push("notes".into());
            }
            if notes::hand_over(&lines) {
                return;
            }
            let tab = if name == "tasks" { notes::Tab::Tasks } else { notes::Tab::Notes };
            Box::new(notes::Notes::new(tab, files))
        }
        "fetch" if cfg!(feature = "base") => return fetch::run(args.collect()),
        "calc" if cfg!(feature = "base") => Box::new(calc::Calc::new(args.next().as_deref())),
        "settings" if cfg!(feature = "base") => {
            // One window: a second launch raises the first.
            let page = args.next();
            if settings::raise_running(page.as_deref()) {
                return;
            }
            Box::new(settings::SettingsWin::new(page.as_deref()))
        }
        "music" if cfg!(feature = "base") => {
            if args.next().as_deref() == Some("again") {
                return music::again();
            }
            // One window: a second launch raises the first.
            if app::raise_running("leafy-music") {
                return;
            }
            Box::new(music::MusicWin::new())
        }
        "gallery" if cfg!(feature = "base") => {
            let start = args.next().map(|a| {
                let a = a.strip_prefix("file://").map(str::to_string).unwrap_or(a);
                std::env::current_dir().unwrap_or_default().join(a)
            });
            match &start {
                Some(p) if gallery::Gallery::plays(p) => return,
                None if app::raise_running("leafy-gallery") => return,
                _ => {}
            }
            Box::new(gallery::Gallery::new(start))
        }
        "draw" | "edit" if cfg!(any(feature = "draw", feature = "edit")) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let file = args.next().map(|a| cwd.join(a.strip_prefix("file://").unwrap_or(&a)));
            Box::new(draw::Draw::new(name == "edit", file))
        }
        "animate" if cfg!(feature = "animate") => {
            let cwd = std::env::current_dir().unwrap_or_default();
            Box::new(draw::Draw::animator(args.next().map(|a| cwd.join(a.strip_prefix("file://").unwrap_or(&a)))))
        }
        "video" if cfg!(feature = "video") => {
            let cwd = std::env::current_dir().unwrap_or_default();
            Box::new(video::Video::new(args.by_ref().map(|a| cwd.join(a.strip_prefix("file://").unwrap_or(&a))).collect()))
        }
        "store" if cfg!(feature = "base") => match (args.next(), args.next()) {
            (Some(verb), None) if verb == "update" => Box::new(store::Store::updating()),
            (Some(verb), Some(name)) if verb == "get" => Box::new(store::Store::wanting(&name)),
            (Some(verb), Some(id)) if verb == "remove" => Box::new(store::Store::new(None, Some(&id))),
            (Some(line), None) if line.starts_with("remove ") => Box::new(store::Store::new(None, Some(line["remove ".len()..].trim()))),
            (None, _) if app::raise_running("leafy-store") => return,
            (file, _) => Box::new(store::Store::new(file.map(|f| std::env::current_dir().unwrap_or_default().join(f)), None)),
        },
        "web" if cfg!(feature = "base") => {
            let (name, url) = (args.next().unwrap_or_default(), args.next().unwrap_or_default());
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                eprintln!("leafy-app: web needs a name and an address");
                std::process::exit(2);
            }
            if let Err(err) = store::run_web(&name, &url) {
                eprintln!("leafy-app: {err}");
                std::process::exit(1);
            }
            return;
        }
        "walls" if cfg!(feature = "base") => {
            if app::raise_running("leafy-walls") {
                return;
            }
            Box::new(walls::Walls::new())
        }
        "ai" if cfg!(feature = "ai") => match args.next().as_deref() {
            None if app::raise_running("leafy-ai") => return,
            None => Box::new(ai::Ai::new(false)),
            Some("mini") => Box::new(ai::Ai::new(true)),
            Some(site) => {
                let Some((_, name, url)) = leafy_core::appset::AI_SITES.iter().find(|s| s.0 == site) else {
                    eprintln!("leafy-app: unknown AI page `{site}`");
                    std::process::exit(2);
                };
                if let Err(err) = store::run_web(name, url) {
                    eprintln!("leafy-app: {err}");
                    std::process::exit(1);
                }
                return;
            }
        },
        "picker" if cfg!(feature = "picker") => Box::new(gadgets::Picker::new(args.next().as_deref())),
        "monitor" if cfg!(feature = "base") => {
            if app::raise_running("leafy-monitor") {
                return;
            }
            Box::new(monitor::Monitor::new())
        }
        "fx" if cfg!(feature = "base") => {
            if app::raise_running("leafy-fx") {
                return;
            }
            Box::new(fx::FxWin::new())
        }
        "clock" if cfg!(feature = "base") => {
            let tab = args.next();
            if tab.is_none() && app::raise_running("leafy-clock") {
                return;
            }
            Box::new(clock::ClockWin::new(tab.as_deref()))
        }
        "sandbox" if cfg!(feature = "sandbox") => {
            let files: Vec<std::ffi::OsString> = args.by_ref().map(Into::into).collect();
            if files.first().is_some_and(|f| f == "run") {
                match sandbox::run(files[1..].to_vec()) {
                    Ok(code) => std::process::exit(code),
                    Err(err) => {
                        eprintln!("leafy-app: {err}");
                        std::process::exit(1);
                    }
                }
            }
            if files.is_empty() && app::raise_running("leafy-sandbox") {
                return;
            }
            Box::new(sandbox::Sandbox::new(files.into_iter().map(Into::into).collect()))
        }
        "clicker" if cfg!(feature = "clicker") => {
            if app::raise_running("leafy-clicker") {
                return;
            }
            Box::new(gadgets::Clicker::new())
        }
        "cut" if cfg!(feature = "cut") => {
            let files: Vec<std::path::PathBuf> = args.by_ref().map(std::path::PathBuf::from).collect();
            if files.is_empty() && app::raise_running("leafy-cut") {
                return;
            }
            Box::new(cut::Cut::new(files))
        }
        "record" if cfg!(feature = "record") => {
            let verb = args.by_ref().collect::<Vec<_>>().join(" ");
            if record::tell(&verb) {
                if verb.is_empty() {
                    app::raise_running("leafy-record");
                }
                return;
            }
            if matches!(verb.as_str(), "stop" | "pause" | "save" | "shot" | "mic") {
                eprintln!("leafy-app: the recorder is not open");
                std::process::exit(1);
            }
            Box::new(record::Recorder::new(Some(&verb)))
        }
        "studio" if cfg!(feature = "studio") => {
            let file = args.next().map(std::path::PathBuf::from);
            if file.is_none() && app::raise_running("leafy-studio") {
                return;
            }
            Box::new(studio::Studio::new(file))
        }
        "cookie" if cfg!(feature = "cookie") => {
            // Two windows would write over each other's cookies.
            if app::raise_running("leafy-cookie") {
                return;
            }
            Box::new(games::Cookie::new())
        }
        "craft" if cfg!(feature = "craft") => {
            if app::raise_running("leafy-craft") {
                return;
            }
            Box::new(craft::Craft::new())
        }
        "aim" if cfg!(feature = "aim") => Box::new(games::Aim::new()),
        kind @ ("show" | "vector" | "pdf") if built(kind) => {
            let file = args.next().map(std::path::PathBuf::from);
            if file.is_none() && app::raise_running(&format!("leafy-{kind}")) {
                return;
            }
            Box::new(board::Board::new(match kind { "show" => board::Kind::Slides, "vector" => board::Kind::Vector, _ => board::Kind::Pdf }, file))
        }
        "write" if cfg!(feature = "write") => {
            let file = args.next().map(std::path::PathBuf::from);
            if file.is_none() && app::raise_running("leafy-write") {
                return;
            }
            Box::new(write::Writer::new(file))
        }
        "sheet" if cfg!(feature = "sheet") => {
            let file = args.next().map(std::path::PathBuf::from);
            if file.is_none() && app::raise_running("leafy-sheet") {
                return;
            }
            Box::new(sheet::SheetWin::new(file))
        }
        "chess" if cfg!(feature = "chess") => {
            if app::raise_running("leafy-chess") {
                return;
            }
            Box::new(chess::Chess::new())
        }
        "dino" if cfg!(feature = "dino") => Box::new(dino::Dino::new()),
        "-h" | "--help" | "help" | "" => {
            print!("{USAGE}");
            return;
        }
        // Pages of Settings.
        page @ ("auto" | "keys") if cfg!(feature = "base") => {
            if settings::raise_running(Some(page)) {
                return;
            }
            Box::new(settings::SettingsWin::new(Some(page)))
        }
        // Which of the extras this program has.
        "list" => return leafy_core::extras::EXTRAS.iter().filter(|e| built(e.0)).for_each(|e| println!("{}", e.0)),
        "get" | "drop" if cfg!(feature = "base") => {
            let names: Vec<String> = args.collect();
            if let Err(err) = if name == "get" { get::get(&names) } else { get::drop_apps(&names) } {
                eprintln!("leafy-app: {err}");
                std::process::exit(1);
            }
            return;
        }
        // For uninstall.sh: what LeafyUI wrote into other programs' files.
        "leave" => {
            if !leafy_browser::leave() {
                eprintln!("Close your web browser first: its settings cannot be put back while it runs.");
                std::process::exit(1);
            }
            leafy_shell::emojiset::system();
            if let Err(err) = leafy_core::fetch::leave() {
                eprintln!("leafy-app: {err}");
                std::process::exit(1);
            }
            return;
        }
        "update" if cfg!(feature = "base") => {
            if let Err(err) = get::update() {
                eprintln!("leafy-app: {err}");
                std::process::exit(1);
            }
            return;
        }
        other => {
            hand_over(other);
            eprintln!("leafy-app: unknown app `{other}`\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(err) = host::run(app) {
        eprintln!("leafy-app: {err}");
        std::process::exit(1);
    }
}

/// Was this program compiled with `name`?
fn built(name: &str) -> bool {
    match name {
        "ai" => cfg!(feature = "ai"),
        "draw" => cfg!(feature = "draw"),
        "animate" => cfg!(feature = "animate"),
        "edit" => cfg!(feature = "edit"),
        "video" => cfg!(feature = "video"),
        "cut" => cfg!(feature = "cut"),
        "record" => cfg!(feature = "record"),
        "studio" => cfg!(feature = "studio"),
        "picker" => cfg!(feature = "picker"),
        "clicker" => cfg!(feature = "clicker"),
        "sandbox" => cfg!(feature = "sandbox"),
        "cookie" => cfg!(feature = "cookie"),
        "aim" => cfg!(feature = "aim"),
        "pdf" => cfg!(feature = "pdf"),
        "show" => cfg!(feature = "show"),
        "vector" => cfg!(feature = "vector"),
        "write" => cfg!(feature = "write"),
        "sheet" => cfg!(feature = "sheet"),
        "craft" => cfg!(feature = "craft"),
        "chess" => cfg!(feature = "chess"),
        "dino" => cfg!(feature = "dino"),
        // `game` is a part of the shell; whoever built all of the rest has it.
        _ => cfg!(all(feature = "base", feature = "aim")),
    }
}

/// `name` is not in this program: an app from the Store has one of its own,
/// one not installed yet is shown in the Store, and what LeafyUI comes with
/// is in the usual `leafy-app`.
fn hand_over(name: &str) {
    use std::os::unix::process::CommandExt;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = |exe: std::path::PathBuf, args: &[String]| {
        eprintln!("leafy-app: {}", std::process::Command::new(exe).args(args).exec());
        std::process::exit(1);
    };
    if leafy_core::extras::find(name).is_some() {
        let own = leafy_core::extras::file(name);
        if own.exists() {
            run(own, &args);
        }
        run(leafy_core::extras::app_exe(), &["store".into(), "get".into(), name.into()]);
    }
    if !cfg!(feature = "base") && !matches!(name, "-h" | "--help" | "help" | "") {
        run(leafy_core::extras::app_exe(), &args);
    }
}
