//! Files as a window: `leafy_apps::files` paints and does the filesystem
//! work; this maps pointer and keys onto it (selection rectangle, Ctrl and
//! Shift clicks, search, rename, clipboard of paths).

use leafy_core::spring::ease_out_cubic as ease;
use crate::app::{open_path, sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT, BTN_RIGHT};
use crate::ui::{self, glyph, BOLD, REGULAR};
use leafy_apps::files::{self, FilesHit, FilesPanel};
use leafy_core::fsio::{self, Progress};
use leafy_core::i18n::{counted, t};
use leafy_core::layout::Rect;
use leafy_core::Color;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Files {
    mine: leafy_core::appset::Mine,
    panel: FilesPanel,
    /// Marks from before a Ctrl-drag (the rectangle adds to them).
    band_base: BTreeSet<usize>,
    /// Where a press on a file started, and whether its click waits for the
    /// release (several are selected: this may be the start of a drag).
    press: Option<(f32, f32, usize, bool)>,
    /// Files being dragged, and the pointer.
    drag: Option<(Vec<PathBuf>, f32, f32)>,
    menu: Option<Menu>,
    ask: Option<Ask>,
    /// Buttons this window draws over the panel, and the one pressed.
    zones: Vec<(Rect, Zone)>,
    armed: Option<Zone>,
    /// Size and scale as last painted.
    area: Rect,
    scale: f32,
    /// The listed folder and its mtime when last looked at.
    dir_stamp: Option<(std::path::PathBuf, Option<std::time::SystemTime>)>,
    /// System sounds (opening a folder, deleting), as set when it opened.
    sounds: leafy_core::config::SoundsConfig,
    drives: Drives,
    /// Copies, moves and archives running on threads.
    jobs: Vec<Running>,
}

struct Running {
    done: std::sync::mpsc::Receiver<files::JobDone>,
    progress: Arc<Progress>,
    doing: &'static str,
    /// Its share is one of bytes (or of files), not unknown.
    since: std::time::Instant,
}

/// What a menu row, a dialog or a button of this window does.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Open(PathBuf),
    OpenHere(PathBuf),
    NewWindow(PathBuf),
    Terminal(PathBuf),
    Sandbox(PathBuf),
    Cut,
    Copy,
    Paste,
    Rename,
    Archive,
    Trash,
    Restore,
    /// Ask first, then delete the selection for good.
    Delete,
    /// Ask first, then empty the trash being shown (or the home one).
    Empty,
    Erase(Vec<PathBuf>, bool),
    NewFolder,
    NewFile,
    Undo,
    SelectAll,
    Hidden,
    Mount(usize),
    Eject(usize),
    CancelJobs,
}

#[derive(Clone, Debug, PartialEq)]
enum Zone {
    Do(Act),
    Row(usize),
    Yes,
    No,
}

/// The context menu: groups of rows, at the pointer.
struct Menu {
    at: (f32, f32),
    rows: Vec<(char, &'static str, Act, bool)>,
    since: std::time::Instant,
    /// Row chosen with the keys.
    on: Option<usize>,
}

/// A question before something that cannot be undone.
struct Ask {
    title: String,
    text: String,
    yes: &'static str,
    act: Act,
    since: std::time::Instant,
}

/// What a drive job sends back from its thread.
enum DriveMsg {
    List(Vec<files::Drive>),
    /// `udisksctl mount` finished for this device.
    Mounted(String, bool),
    /// `udisksctl unmount` (and `power-off`): the drive, and how it went.
    Unmounted(files::Drive, Result<(), String>),
}

/// The drives column's background work, as Glitter's Files: `lsblk` on a
/// thread, again after a udev block event (one `udevadm monitor` for the
/// window's life), mounting and unmounting with udisksctl.
struct Drives {
    tx: std::sync::mpsc::Sender<DriveMsg>,
    rx: std::sync::mpsc::Receiver<DriveMsg>,
    udev: Option<std::sync::mpsc::Receiver<String>>,
    /// A listing to run at this time (events come in bursts).
    due: Option<std::time::Instant>,
    /// Jobs running.
    busy: usize,
    last_list: std::time::Instant,
    /// Open this device's folder once a listing shows it mounted.
    go: Option<String>,
}

impl Drives {
    fn new() -> Drives {
        let (tx, rx) = std::sync::mpsc::channel();
        let udev = if cfg!(test) {
            None
        } else {
            leafy_core::proc::follow_lines(std::process::Command::new("udevadm").args(["monitor", "--udev", "--subsystem-match=block"]), |l| l.starts_with("UDEV"))
        };
        let mut d = Drives { tx, rx, udev, due: None, busy: 0, last_list: std::time::Instant::now(), go: None };
        d.list();
        d
    }

    fn job(&mut self, work: impl FnOnce() -> DriveMsg + Send + 'static) {
        if cfg!(test) {
            return;
        }
        self.busy += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    fn list(&mut self) {
        self.last_list = std::time::Instant::now();
        self.job(|| {
            if std::env::var_os("LEAFY_SANDBOX").is_some() {
                // They can be seen, not opened.
                return DriveMsg::List(Vec::new());
            }
            let out = leafy_core::proc::run_capture(std::process::Command::new("lsblk").args(files::LSBLK), std::time::Duration::from_secs(4));
            DriveMsg::List(out.map(|j| files::parse_drives(&j)).unwrap_or_default())
        });
    }

    fn mount(&mut self, dev: String) {
        self.job(move || {
            let ok = leafy_core::proc::run_capture(std::process::Command::new("udisksctl").args(["mount", "--no-user-interaction", "-b", &dev]), std::time::Duration::from_secs(30)).is_some();
            DriveMsg::Mounted(dev, ok)
        });
    }

    fn unmount(&mut self, drive: files::Drive) {
        self.job(move || {
            let run = |args: &[&str]| leafy_core::proc::run_capture(std::process::Command::new("udisksctl").args(args), std::time::Duration::from_secs(30)).is_some();
            let r = if !run(&["unmount", "--no-user-interaction", "-b", &drive.dev]) {
                Err(leafy_core::i18n::t("Could not unmount (is the drive in use?)").to_string())
            } else if drive.removable && !drive.disk.is_empty() && !run(&["power-off", "--no-user-interaction", "-b", &drive.disk]) {
                Err(leafy_core::i18n::t("Unmounted, but the drive could not be powered off").to_string())
            } else {
                Ok(())
            };
            DriveMsg::Unmounted(drive, r)
        });
    }

    /// Take what came back; `true` when there is something to draw.
    fn poll(&mut self, panel: &mut FilesPanel) -> bool {
        let now = std::time::Instant::now();
        if let Some(rx) = &self.udev {
            let mut events = false;
            loop {
                match rx.try_recv() {
                    Ok(_) => events = true,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.udev = None;
                        break;
                    }
                }
            }
            if events {
                self.due = Some(now + std::time::Duration::from_millis(700));
            }
        }
        // Without udev, look now and then.
        if self.udev.is_none() && self.busy == 0 && now.duration_since(self.last_list).as_secs() >= 30 {
            self.due = Some(now);
        }
        if self.due.is_some_and(|d| now >= d) && self.busy == 0 {
            self.due = None;
            self.list();
        }
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.busy = self.busy.saturating_sub(1);
            changed = true;
            match msg {
                DriveMsg::List(list) => {
                    panel.drives = list;
                    if let Some(dev) = self.go.take() {
                        match panel.drives.iter().find(|d| d.dev == dev).and_then(|d| d.path.clone()) {
                            Some(path) => {
                                panel.open_path(&path);
                            }
                            None => panel.status = leafy_core::i18n::t("Could not mount (unsupported file system or no permission)").to_string(),
                        }
                    }
                }
                DriveMsg::Mounted(dev, ok) => {
                    if ok {
                        self.go = Some(dev);
                    } else {
                        panel.status = leafy_core::i18n::t("Could not mount (unsupported file system or no permission)").to_string();
                    }
                    self.list();
                }
                DriveMsg::Unmounted(drive, r) => {
                    match r {
                        Ok(()) => {
                            let what = if drive.removable { "Can be removed safely" } else { "Unmounted" };
                            panel.status = format!("{}: {}", leafy_core::i18n::t(what), drive.label);
                        }
                        Err(e) => panel.status = e,
                    }
                    // Out of a folder that is gone.
                    if drive.path.as_ref().is_some_and(|p| panel.current.starts_with(p)) && !panel.current.exists() {
                        panel.open_path(&files::home_dir());
                    }
                    self.list();
                }
            }
        }
        changed
    }
}

impl Files {
    pub fn new(start: Option<std::path::PathBuf>) -> Files {
        let mut panel = FilesPanel::default();
        panel.open = true;
        let mine = crate::kit::mine();
        panel.grid = mine.index("files_view") == 0;
        panel.sort = [files::SortBy::Name, files::SortBy::Size, files::SortBy::Date][mine.index("files_sort")];
        panel.show_hidden = mine.on("files_hidden");
        panel.refresh();
        if let Some(dir) = start.filter(|d| d.is_dir()) {
            panel.open_path(&dir);
            panel.back.clear();
        }
        let sounds = leafy_core::config::Config::load(&leafy_core::paths::config_file()).map(|c| c.sounds).unwrap_or_default();
        Files { mine, panel, band_base: BTreeSet::new(), press: None, drag: None, menu: None, ask: None, zones: Vec::new(), armed: None, area: Rect::default(), scale: 1.0, dir_stamp: None, sounds, drives: Drives::new(), jobs: Vec::new() }
    }

    /// Run a paste, an archive… beside the window, which stays alive.
    fn start(&mut self, job: Option<files::Job>) {
        let Some(job) = job else { return };
        let doing = job.doing();
        self.panel.status = doing.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let progress = Arc::new(Progress::default());
        let told = progress.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job.run_with(&told));
        });
        self.jobs.push(Running { done: rx, progress, doing, since: std::time::Instant::now() });
    }

    /// Take the finished jobs; `true` when there is something to draw.
    fn poll_jobs(&mut self) -> bool {
        if self.jobs.is_empty() {
            return false;
        }
        let (panel, sounds) = (&mut self.panel, &self.sounds);
        self.jobs.retain(|job| match job.done.try_recv() {
            Ok(done) => {
                if let Some(id) = done.sound {
                    leafy_core::sounds::play(sounds, id);
                }
                panel.job_done(done);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        if let Some(job) = self.jobs.first() {
            self.panel.status = match job.progress.part() {
                Some(part) => format!("{} {:.0}%", job.doing, part * 100.0),
                None => job.doing.to_string(),
            };
        }
        true
    }

    /// The trash being shown, if one is.
    fn bin(&self) -> Option<PathBuf> {
        fsio::trash_of(&self.panel.current)
    }

    fn ask(&mut self, title: String, text: &str, yes: &'static str, act: Act) {
        self.menu = None;
        self.ask = Some(Ask { title, text: t(text).to_string(), yes: t(yes), act, since: std::time::Instant::now() });
    }

    fn act(&mut self, act: Act) {
        let in_bin = self.bin().is_some();
        let p = &mut self.panel;
        match act {
            Act::Open(path) => open_path(&path),
            Act::OpenHere(path) => {
                if !path.exists() && path == fsio::home_trash().join("files") {
                    // Nothing was ever thrown away: show it empty.
                    let _ = std::fs::create_dir_all(&path);
                }
                if path.exists() {
                    p.open_path(&path);
                } else {
                    p.status = format!("{}: {}", t("Missing"), path.display());
                }
            }
            Act::NewWindow(path) => {
                if let Ok(exe) = std::env::current_exe() {
                    crate::app::spawn(&format!("{} files {}", quote(&exe), quote(&path)));
                }
            }
            Act::Sandbox(path) => crate::app::spawn(&format!("{} sandbox {}", quote(&leafy_core::extras::app_exe()), quote(&path))),
            Act::Terminal(path) => crate::app::spawn(&format!("sh -c 'cd \"$1\" && exec {}' sh {}", leafy_shell::apps::terminal(), quote(&path))),
            Act::Cut => p.copy_selected(true),
            Act::Copy => p.copy_selected(false),
            Act::Paste => {
                let job = p.paste_job();
                self.start(job);
            }
            Act::Rename => {
                p.start_rename();
            }
            Act::Archive => {
                let job = p.archive_job();
                self.start(job);
            }
            Act::Trash if in_bin => self.act(Act::Delete),
            Act::Trash => {
                let r = self.panel.trash_selected();
                self.trashed(r);
            }
            Act::Restore => {
                let items: Vec<PathBuf> = p.picked().into_iter().map(|e| e.path).collect();
                if items.is_empty() {
                    p.status = t("Nothing selected").to_string();
                } else {
                    self.start(Some(files::Job::Restore { items }));
                }
            }
            Act::Delete => {
                let picked = p.picked();
                let title = match picked.as_slice() {
                    [] => {
                        p.status = t("Nothing selected").to_string();
                        return;
                    }
                    [one] => format!("{} „{}”?", t("Delete for good:"), one.name),
                    many => format!("{} {}?", t("Delete for good:"), counted(many.len(), ["item", "items"], ["element", "elementy", "elementów"])),
                };
                let items = picked.into_iter().map(|e| e.path).collect();
                self.ask(title, "This cannot be undone.", "Delete", Act::Erase(items, false));
            }
            Act::Empty => {
                let bin = self.bin().unwrap_or_else(fsio::home_trash).join("files");
                let items: Vec<PathBuf> = std::fs::read_dir(bin).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
                if items.is_empty() {
                    self.panel.status = t("The Trash is empty").to_string();
                } else {
                    let n = counted(items.len(), ["item", "items"], ["element", "elementy", "elementów"]);
                    self.ask(format!("{} ({n})", t("Empty the Trash?")), "This cannot be undone.", "Empty", Act::Erase(items, true));
                }
            }
            Act::Erase(items, all) => self.start(Some(files::Job::Erase { items, all })),
            Act::NewFolder => {
                let r = p.new_folder();
                self.report(r);
            }
            Act::NewFile => {
                let r = p.new_file();
                self.report(r);
            }
            Act::Undo => {
                let job = p.undo_job();
                self.start(job);
            }
            Act::SelectAll => p.select_all(),
            Act::Hidden => p.toggle_hidden(),
            Act::Mount(i) => {
                if let Some(d) = p.drives.get(i).cloned() {
                    match d.path {
                        Some(path) => {
                            p.open_path(&path);
                        }
                        None if d.fstype.is_empty() => p.status = t("No file system").to_string(),
                        None => {
                            p.status = t("Mounting…").to_string();
                            self.drives.mount(d.dev);
                        }
                    }
                }
            }
            Act::Eject(i) => {
                if let Some(d) = p.drives.get(i).cloned() {
                    p.status = t("Unmounting…").to_string();
                    self.drives.unmount(d);
                }
            }
            Act::CancelJobs => self.jobs.iter().for_each(|j| j.progress.stop()),
        }
    }

    /// The right button: the menu for what is under it.
    fn open_menu(&mut self, area: Rect, scale: f32, x: f32, y: f32) {
        let layout = files::layout_for(area, scale);
        let in_bin = self.bin().is_some();
        let p = &mut self.panel;
        let mut rows: Vec<(char, &'static str, Act, bool)> = Vec::new();
        match files::hit(p, &layout, x, y) {
            FilesHit::Entry(vi) => {
                // Outside the selection: this one becomes it.
                if !p.is_marked(vi) {
                    p.marked = BTreeSet::from([vi]);
                    p.selected = Some(vi);
                }
                let picked = p.picked();
                if in_bin {
                    rows.push((glyph::UNDO, "Restore", Act::Restore, false));
                    rows.push((glyph::TRASH, "Delete for good", Act::Delete, true));
                } else {
                    if let [one] = picked.as_slice() {
                        if one.is_dir {
                            rows.push((glyph::FOLDER, "Open", Act::OpenHere(one.path.clone()), false));
                            rows.push((glyph::PLUS, "Open in a new window", Act::NewWindow(one.path.clone()), false));
                            rows.push((glyph::TERMINAL, "Open in terminal", Act::Terminal(one.path.clone()), false));
                        } else {
                            rows.push((glyph::FILE, "Open", Act::Open(one.path.clone()), false));
                            if crate::jail::is_program(&one.path) && leafy_core::extras::have("sandbox") {
                                rows.push((glyph::PLAY, "Try in the Sandbox", Act::Sandbox(one.path.clone()), false));
                            }
                        }
                    }
                    rows.push((glyph::SCISSORS, "Cut out", Act::Cut, false));
                    rows.push((glyph::COPY, "Copy", Act::Copy, false));
                    if picked.len() == 1 {
                        rows.push((glyph::PENCIL, "Rename", Act::Rename, false));
                    }
                    let unpack = matches!(picked.as_slice(), [one] if !one.is_dir && files::archive_kind(&one.name).is_some());
                    rows.push((glyph::FILE_ZIP, if unpack { "Extract" } else { "Pack" }, Act::Archive, false));
                    rows.push((glyph::TRASH, "Move to Trash", Act::Trash, true));
                }
            }
            FilesHit::Place(i) => {
                let Some(place) = files::places().into_iter().nth(i) else { return };
                rows.push((glyph::FOLDER, "Open", Act::OpenHere(place.path.clone()), false));
                if i == files::TRASH_PLACE {
                    if !in_bin || p.current.starts_with(fsio::home_trash()) {
                        rows.push((glyph::TRASH, "Empty the Trash", Act::Empty, true));
                    }
                } else {
                    rows.push((glyph::PLUS, "Open in a new window", Act::NewWindow(place.path.clone()), false));
                    rows.push((glyph::TERMINAL, "Open in terminal", Act::Terminal(place.path), false));
                }
            }
            FilesHit::Drive(i) | FilesHit::Eject(i) => {
                let Some(d) = p.drives.get(i) else { return };
                rows.push((glyph::HARD_DRIVE, if d.path.is_some() { "Open" } else { "Mount and open" }, Act::Mount(i), false));
                if let Some(path) = &d.path {
                    rows.push((glyph::PLUS, "Open in a new window", Act::NewWindow(path.clone()), false));
                    rows.push((glyph::TERMINAL, "Open in terminal", Act::Terminal(path.clone()), false));
                    if let Some(bin) = fsio::drive_trash(path) {
                        rows.push((glyph::TRASH, "The drive's Trash", Act::OpenHere(bin.join("files")), false));
                    }
                }
                if d.ejectable() {
                    rows.push((glyph::EJECT, if d.removable { "Remove safely" } else { "Unmount" }, Act::Eject(i), false));
                }
            }
            _ if layout.content.contains(x, y) => {
                if in_bin {
                    rows.push((glyph::TRASH, "Empty the Trash", Act::Empty, true));
                } else {
                    rows.push((glyph::FOLDER_PLUS, "New folder", Act::NewFolder, false));
                    rows.push((glyph::FILE, "New text file", Act::NewFile, false));
                    p.take_shared();
                    if !p.clipboard.is_empty() {
                        rows.push((glyph::CLIPBOARD, "Paste", Act::Paste, false));
                    }
                    rows.push((glyph::TERMINAL, "Open in terminal", Act::Terminal(p.current.clone()), false));
                }
                if !p.undo.is_empty() {
                    rows.push((glyph::UNDO, "Undo", Act::Undo, false));
                }
                rows.push((glyph::LIST_CHECKS, "Select all", Act::SelectAll, false));
                rows.push((glyph::EYE, if p.show_hidden { "Hide hidden files" } else { "Show hidden files" }, Act::Hidden, false));
            }
            _ => return,
        }
        for row in &mut rows {
            row.1 = t(row.1);
        }
        self.menu = Some(Menu { at: (x, y), rows, since: std::time::Instant::now(), on: None });
    }

    fn pick(&mut self, i: usize) {
        if let Some(menu) = self.menu.take() {
            if let Some((_, _, act, _)) = menu.rows.into_iter().nth(i) {
                self.act(act);
            }
        }
    }

    // ---- dragging files ----

    /// The folder files let go of at (`x`, `y`) would go to, and its outline.
    fn target(&self, x: f32, y: f32) -> Option<(PathBuf, Rect)> {
        let (path, r) = self.place_at(x, y)?;
        let (items, _, _) = self.drag.as_ref()?;
        // Not into itself, nor to where they already are.
        let fits = items.iter().all(|i| !path.starts_with(i)) && items.iter().any(|i| i.parent() != Some(path.as_path()));
        fits.then_some((path, r))
    }

    /// The folder drawn at this point.
    fn place_at(&self, x: f32, y: f32) -> Option<(PathBuf, Rect)> {
        let layout = files::layout_for(self.area, self.scale);
        let p = &self.panel;
        Some(match files::hit(p, &layout, x, y) {
            FilesHit::Entry(vi) => {
                let e = p.visible.get(vi).and_then(|i| p.entries.get(*i)).filter(|e| e.is_dir)?;
                (e.path.clone(), p.rows.iter().find(|r| r.1 == vi)?.0)
            }
            FilesHit::Place(i) => {
                let r = files::side_rows(p, &layout).into_iter().find(|r| r.0 == files::SideItem::Place(i))?.1;
                (files::places().into_iter().nth(i)?.path, r)
            }
            FilesHit::Drive(i) => {
                let r = files::side_rows(p, &layout).into_iter().find(|r| r.0 == files::SideItem::Drive(i))?.1;
                (p.drives.get(i)?.path.clone()?, r)
            }
            _ => return None,
        })
    }

    /// Let go of the dragged files. On one drive they move, to another they
    /// are copied, as everywhere; Ctrl always copies.
    fn dropped(&mut self, x: f32, y: f32, ctrl: bool) {
        let to = self.target(x, y).map(|t| t.0);
        self.panel.drop = None;
        let Some((items, _, _)) = self.drag.take() else { return };
        let Some(dir) = to else { return };
        if dir == fsio::home_trash().join("files") {
            if self.bin().is_none() {
                self.act(Act::Trash);
            }
            return;
        }
        if self.bin().is_some() {
            // Out of a trash its note would stay behind.
            self.panel.status = t("Use Restore to take things out of the Trash").to_string();
            return;
        }
        self.put(items, dir, ctrl);
    }

    fn put(&mut self, items: Vec<PathBuf>, dir: PathBuf, copy: bool) {
        if dir == fsio::home_trash().join("files") {
            return self.start(Some(files::Job::Trash { items }));
        }
        // Not into itself.
        let items: Vec<PathBuf> = items.into_iter().filter(|i| !dir.starts_with(i)).collect();
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        let cut = !copy && items.first().is_some_and(|i| dev(i) == dev(&dir));
        self.start(Some(files::Job::Paste { sources: items, cut, dir }));
    }

    // ---- painting over the panel ----

    /// Buttons in the status row: a running job's, or the trash's.
    fn actions(&self) -> Vec<(Option<char>, &'static str, Act)> {
        if !self.jobs.is_empty() {
            return vec![(Some(glyph::X), t("Cancel"), Act::CancelJobs)];
        }
        if self.bin().is_none() {
            return Vec::new();
        }
        let mut v = Vec::new();
        if self.panel.selected_entry().is_some() || !self.panel.marked.is_empty() {
            v.push((Some(glyph::UNDO), t("Restore"), Act::Restore));
            v.push((Some(glyph::X), t("Delete"), Act::Delete));
        }
        if !self.panel.entries.is_empty() {
            v.push((Some(glyph::TRASH), t("Empty"), Act::Empty));
        }
        v
    }

    fn paint_actions(&mut self, ui: &mut Ui, actions: Vec<(Option<char>, &'static str, Act)>) {
        let s = ui.scale;
        let row = files::layout_for(self.area, s).status;
        let mut x = row.right();
        for (ch, text, act) in actions.into_iter().rev() {
            let w = action_width(ui, text);
            x -= w;
            let r = Rect::new(x, row.y + (row.h - 36.0 * s) * 0.5, w, 36.0 * s);
            ui::pill_button(ui, &format!("act-{text}"), r, ch, text, false);
            self.zones.push((r, Zone::Do(act)));
            x -= 6.0 * s;
        }
        // How far a job is, on the status row's lower edge.
        if let Some(job) = self.jobs.first() {
            let bar = Rect::new(row.x + 6.0 * s, row.bottom() - 5.0 * s, (x - row.x - 16.0 * s).max(0.0), 4.0 * s);
            let r = &ui.theme.roles;
            ui.scene.push_solid(bar, bar.h * 0.5, r.container_highest);
            let part = match job.progress.part() {
                Some(part) => Rect::new(bar.x, bar.y, (bar.w * ui.fx.spring("job", part)).clamp(bar.h, bar.w.max(bar.h)), bar.h),
                None => {
                    let k = (job.since.elapsed().as_secs_f32() * 1.6).sin() * 0.5 + 0.5;
                    Rect::new(bar.x + bar.w * 0.7 * k, bar.y, bar.w * 0.3, bar.h)
                }
            };
            ui.scene.push_solid(part, bar.h * 0.5, r.primary);
        }
    }

    fn paint_menu(&mut self, ui: &mut Ui) {
        let Some(menu) = &self.menu else { return };
        let s = ui.scale;
        let r = ui.theme.roles.clone();
        let (rh, gap) = (44.0 * s, 2.0 * s);
        let text_w = menu.rows.iter().map(|row| ui.text.measure(row.1, REGULAR, 14.0 * s)).fold(0.0, f32::max);
        let w = text_w + 72.0 * s;
        let h = menu.rows.len() as f32 * rh - gap;
        let k = ease(menu.since.elapsed().as_secs_f32() / 0.16);
        let x = menu.at.0.min(self.area.right() - w - 8.0 * s).max(self.area.x);
        // Upwards when there is no room below.
        let up = menu.at.1 + h + 8.0 * s > self.area.bottom();
        let y = if up { (menu.at.1 - h).max(self.area.y + 4.0 * s) } else { menu.at.1 };
        let card = Rect::new(x, y, w, h);
        let start = ui.scene.cmds.len();
        let rows = menu.rows.len();
        ui::menu_shadow(ui, card, 20.0 * s);
        for (i, (ch, text, _, danger)) in menu.rows.iter().enumerate() {
            let q = Rect::new(card.x, card.y + i as f32 * rh, card.w, rh - gap);
            let lit = ui.hover_mix(&format!("menu{i}"), q).max(if menu.on == Some(i) { 1.0 } else { 0.0 });
            let fg = if *danger { r.error } else { r.on_surface };
            ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, rows, 20.0 * s, 5.0 * s), r.container_high.mix(fg, 0.12 * lit));
            ui::icon(ui, Rect::new(q.x + 8.0 * s, q.y, 28.0 * s, q.h), *ch, 17.0, fg);
            ui::label(ui, text, REGULAR, 14.0, q.x + 44.0 * s, q.y + q.h * 0.5, fg, q);
            self.zones.push((q, Zone::Row(i)));
        }
        ui.scene.transform_from(start, (menu.at.0, if up { card.bottom() } else { card.y }), 0.92 + 0.08 * k, 0.0, 0.0);
        ui.scene.fade_from(start, k);
    }

    fn paint_ask(&mut self, ui: &mut Ui) {
        let Some(ask) = &self.ask else { return };
        let s = ui.scale;
        let r = &ui.theme.roles;
        let k = ease(ask.since.elapsed().as_secs_f32() / 0.2);
        ui.scene.push_solid(self.area, 0.0, Color::rgba(0, 0, 0, 130).with_alpha(0.5 * k));
        let w = (420.0 * s).min(self.area.w - 40.0 * s);
        let card = Rect::new(self.area.x + (self.area.w - w) * 0.5, self.area.y + (self.area.h - 172.0 * s) * 0.45, w, 172.0 * s);
        let start = ui.scene.cmds.len();
        ui.scene.push_shadow_off(card, 6.0 * s, 28.0 * s, Color::rgba(0, 0, 0, 110), 24.0 * s);
        ui.scene.push_solid(card, 28.0 * s, r.container);
        let title = ui::fit(ui, &ask.title, BOLD, 17.0, w - 48.0 * s);
        ui::label(ui, &title, BOLD, 17.0, card.x + 24.0 * s, card.y + 38.0 * s, r.on_surface, card);
        ui::label(ui, &ask.text, REGULAR, 14.0, card.x + 24.0 * s, card.y + 70.0 * s, r.on_surface_variant, card);
        let (bh, gap) = (42.0 * s, 8.0 * s);
        let bw = (w - 48.0 * s - gap) * 0.5;
        let no = Rect::new(card.x + 24.0 * s, card.bottom() - 20.0 * s - bh, bw, bh);
        let yes = Rect::new(no.right() + gap, no.y, bw, bh);
        ui::pill_button(ui, "ask-no", no, None, t("Cancel"), false);
        ui::pill_button(ui, "ask-yes", yes, None, ask.yes, true);
        self.zones.push((no, Zone::No));
        self.zones.push((yes, Zone::Yes));
        ui.scene.transform_from(start, (card.x + card.w * 0.5, card.y + card.h * 0.5), 0.9 + 0.1 * k, 0.0, 0.0);
        ui.scene.fade_from(start, k);
    }

    fn paint_drag(&mut self, ui: &mut Ui) {
        let Some((items, x, y)) = &self.drag else { return };
        let s = ui.scale;
        let text = match items.as_slice() {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => counted(many.len(), ["item", "items"], ["element", "elementy", "elementów"]),
        };
        let text = ui::fit(ui, &text, BOLD, 13.0, 220.0 * s);
        let w = ui.text.measure(&text, BOLD, 13.0 * s) + 52.0 * s;
        let pill = Rect::new(x + 12.0 * s, y + 10.0 * s, w, 38.0 * s);
        let r = &ui.theme.roles;
        ui.scene.push_shadow_off(pill, 3.0 * s, pill.h * 0.5, Color::rgba(0, 0, 0, 100), 12.0 * s);
        leafy_shell::pane(ui.scene, ui.theme, pill, leafy_render::Corners::uniform(pill.h * 0.5), r.primary);
        ui::icon(ui, Rect::new(pill.x + 10.0 * s, pill.y, 22.0 * s, pill.h), if items.len() == 1 { glyph::FILE } else { glyph::COPY }, 16.0, r.on_primary);
        ui::label(ui, &text, BOLD, 13.0, pill.x + 36.0 * s, pill.y + pill.h * 0.5, r.on_primary, pill);
    }

    /// Moved items to the trash: the delete sound.
    fn trashed(&mut self, r: Result<(), String>) {
        if r.is_ok() {
            leafy_core::sounds::play(&self.sounds, "delete");
        }
        self.report(r);
    }

    fn report<T>(&mut self, r: Result<T, String>) {
        if let Err(e) = r {
            self.panel.status = e;
        }
    }

    fn open(&mut self, path: Option<std::path::PathBuf>) {
        if let Some(path) = path {
            open_path(&path);
        }
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        if self.ask.is_some() {
            match k.sym {
                sym::ESCAPE => self.ask = None,
                sym::RETURN | sym::KP_ENTER => self.answer(),
                _ => return,
            }
            cx.redraw();
            return;
        }
        if let Some(menu) = &mut self.menu {
            let n = menu.rows.len();
            match k.sym {
                sym::ESCAPE => self.menu = None,
                sym::DOWN => menu.on = Some(menu.on.map_or(0, |i| (i + 1) % n)),
                sym::UP => menu.on = Some(menu.on.map_or(n - 1, |i| (i + n - 1) % n)),
                sym::RETURN | sym::KP_ENTER => {
                    if let Some(i) = menu.on {
                        self.pick(i);
                    }
                }
                _ => return,
            }
            cx.redraw();
            return;
        }
        let in_bin = self.bin().is_some();
        let p = &mut self.panel;
        if p.renaming.is_some() {
            match k.sym {
                sym::ESCAPE => p.cancel_rename(),
                sym::RETURN | sym::KP_ENTER => {
                    let r = p.commit_rename();
                    self.report(r);
                }
                sym::BACKSPACE => p.rename_backspace(),
                _ => k.text.chars().for_each(|c| p.rename_push(c)),
            }
            cx.redraw();
            return;
        }
        if k.ctrl {
            match k.sym {
                0x61 => p.select_all(),
                0x63 => p.copy_selected(false),
                0x78 => p.copy_selected(true),
                0x76 if p.searching => {
                    if let Some(text) = crate::textedit::clipboard_get() {
                        let q = format!("{}{}", p.query, text.lines().next().unwrap_or(""));
                        p.set_query(q);
                    }
                }
                0x76 => {
                    let job = p.paste_job();
                    self.start(job);
                }
                0x7a => return self.act(Act::Undo),
                0x66 | 0x6c => p.searching = true,
                0x68 => p.toggle_hidden(),
                0x6e => {
                    let r = p.new_folder();
                    self.report(r);
                }
                _ => return,
            }
            cx.redraw();
            return;
        }
        if k.alt {
            match k.sym {
                sym::LEFT => p.go_back(),
                sym::RIGHT => p.go_forward(),
                sym::UP => p.go_up(),
                _ => return,
            }
            cx.redraw();
            return;
        }
        let mut layout = files::layout_for(self.area, cx.scale);
        layout.content = files::listing_area(p, &layout);
        let (cols, rows) = files::grid_shape(&layout, p.grid, cx.scale);
        let page = (rows * cols) as i32;
        let step = if p.grid { cols as i32 } else { 1 };
        match k.sym {
            sym::ESCAPE => {
                if p.searching || !p.query.is_empty() {
                    p.searching = false;
                    p.set_query(String::new());
                } else {
                    p.marked.clear();
                    p.selected = None;
                }
            }
            sym::BACKSPACE => {
                if p.query.is_empty() {
                    p.go_up();
                } else {
                    let mut q = p.query.clone();
                    q.pop();
                    p.set_query(q);
                }
            }
            sym::UP => p.move_sel(-step),
            sym::DOWN => p.move_sel(step),
            sym::LEFT if p.grid => p.move_sel(-1),
            sym::RIGHT if p.grid => p.move_sel(1),
            sym::PAGE_UP => p.move_sel(-page),
            sym::PAGE_DOWN => p.move_sel(page),
            sym::HOME => p.move_sel(-(p.visible.len() as i32)),
            sym::END => p.move_sel(p.visible.len() as i32),
            sym::DELETE if in_bin || cx.shift => self.act(Act::Delete),
            sym::DELETE => self.act(Act::Trash),
            sym::F2 => {
                p.start_rename();
            }
            sym::F5 => p.refresh(),
            sym::RETURN | sym::KP_ENTER => {
                p.searching = false;
                let path = p.activate_selected();
                self.open(path);
            }
            _ if !k.text.is_empty() => {
                // Typing searches this folder.
                p.searching = true;
                let q = format!("{}{}", p.query, k.text);
                p.set_query(q);
            }
            _ => return,
        }
        cx.redraw();
    }

    fn answer(&mut self) {
        if let Some(ask) = self.ask.take() {
            self.act(ask.act);
        }
    }

    fn click(&mut self, cx: &mut Cx, area: Rect, x: f32, y: f32) {
        let layout = files::layout_for(area, cx.scale);
        let hit = files::hit(&self.panel, &layout, x, y);
        if hit != FilesHit::Search {
            self.panel.searching = false;
        }
        let p = &mut self.panel;
        match hit {
            FilesHit::Close | FilesHit::Outside => {}
            FilesHit::Back => p.go_back(),
            FilesHit::Fwd => p.go_forward(),
            FilesHit::Up => p.go_up(),
            FilesHit::New => {
                let r = p.new_folder();
                self.report(r);
            }
            FilesHit::Rename => {
                p.start_rename();
            }
            FilesHit::Trash => self.act(Act::Trash),
            FilesHit::Copy => p.copy_selected(false),
            FilesHit::Cut => p.copy_selected(true),
            FilesHit::Paste => {
                let job = p.paste_job();
                self.start(job);
            }
            FilesHit::Archive => {
                let job = p.archive_job();
                self.start(job);
            }
            FilesHit::Search => p.searching = true,
            FilesHit::Sort => p.cycle_sort(),
            FilesHit::View => p.toggle_view(),
            FilesHit::Hidden => p.toggle_hidden(),
            FilesHit::Drive(i) => self.act(Act::Mount(i)),
            FilesHit::Eject(i) => self.act(Act::Eject(i)),
            FilesHit::Place(index) => {
                if let Some(place) = files::places().into_iter().nth(index) {
                    self.act(Act::OpenHere(place.path));
                }
            }
            FilesHit::Entry(vi) => {
                let wait = p.marked.len() > 1 && p.is_marked(vi) && !cx.ctrl && !cx.shift;
                self.press = Some((x, y, vi, wait));
                if !wait {
                    let dir = p.current.clone();
                    let path = p.click_with(vi, cx.ctrl, cx.shift);
                    if path.is_some() || p.current != dir {
                        // Opened: nothing under the pointer to drag.
                        self.press = None;
                    }
                    self.open(path);
                }
            }
            FilesHit::Chrome => {
                // Empty space in the listing starts a selection rectangle.
                if layout.content.contains(x, y) {
                    self.band_base = if cx.ctrl { p.marked.clone() } else { BTreeSet::new() };
                    if !cx.ctrl {
                        p.marked.clear();
                        p.selected = None;
                    }
                    p.band = Some((x, y, x, y));
                }
            }
        }
        cx.redraw();
    }
}

impl App for Files {
    fn app_id(&self) -> &'static str {
        "leafy-files"
    }

    fn closing(&mut self) {
        use leafy_core::appset::Change;
        let sort = match self.panel.sort {
            files::SortBy::Name => 0,
            files::SortBy::Size => 1,
            files::SortBy::Date => 2,
        };
        crate::kit::keep(&self.mine, &[("files_view", Change::Index(!self.panel.grid as usize)), ("files_sort", Change::Index(sort)), ("files_hidden", Change::On(self.panel.show_hidden))]);
        // Closing the window must not cut a copy or a move in half.
        for job in self.jobs.drain(..) {
            let _ = job.done.recv();
        }
    }

    fn title(&self) -> String {
        let p = &self.panel.current;
        if fsio::trash_of(p).is_some_and(|b| *p == b.join("files")) {
            return t("Trash").to_string();
        }
        if *p == files::home_dir() {
            return leafy_core::i18n::t("Home").to_string();
        }
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
    }

    fn size(&self) -> (u32, u32) {
        (1040, 680)
    }

    fn takes_files(&self) -> bool {
        true
    }

    fn holds_menu(&self) -> bool {
        true
    }

    fn min_size(&self) -> (u32, u32) {
        (560, 380)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        (self.area, self.scale) = (area, ui.scale);
        self.zones.clear();
        let modal = self.menu.is_some() || self.ask.is_some();
        self.panel.hover = if modal || self.drag.is_some() { None } else { ui.hover };
        let actions = self.actions();
        self.panel.own_actions = actions.iter().map(|(_, text, _)| action_width(ui, text) + 6.0 * ui.scale).sum();
        files::paint(&mut self.panel, area, ui.theme, ui.text, ui.quads, ui.scene, ui.scale);
        self.paint_actions(ui, actions);
        self.paint_drag(ui);
        if modal {
            // Only what is on top can be pressed.
            self.zones.clear();
        }
        self.paint_menu(ui);
        self.paint_ask(ui);
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        let dir = self.panel.current.clone();
        self.handle(cx, area, ev);
        if self.panel.current != dir && !dir.as_os_str().is_empty() {
            leafy_core::sounds::play(&self.sounds, "folder_enter");
        }
    }

    fn animating(&self) -> bool {
        let fresh = |at: &std::time::Instant| at.elapsed().as_secs_f32() < 0.25;
        (self.panel.scroll - self.panel.drawn).abs() > 0.4
            || self.menu.as_ref().is_some_and(|m| fresh(&m.since))
            || self.ask.as_ref().is_some_and(|a| fresh(&a.since))
            || !self.jobs.is_empty()
    }

    fn tick(&mut self, dt: f32) {
        let p = &mut self.panel;
        p.drawn += (p.scroll - p.drawn) * (1.0 - (-dt * 18.0).exp());
        if (p.scroll - p.drawn).abs() <= 0.4 {
            p.drawn = p.scroll;
        }
    }

    fn wakeup(&self) -> Option<std::time::Duration> {
        (!self.jobs.is_empty() || self.drives.busy > 0 || self.drives.due.is_some()).then(|| std::time::Duration::from_millis(200))
    }

    fn poll(&mut self) -> bool {
        let drives = self.drives.poll(&mut self.panel) | self.poll_jobs();
        // Changes made elsewhere show up within a second.
        let stamp = std::fs::metadata(&self.panel.current).and_then(|m| m.modified()).ok();
        let key = (self.panel.current.clone(), stamp);
        let changed = self.dir_stamp.as_ref().is_some_and(|(p, t)| *p == key.0 && *t != key.1);
        self.dir_stamp = Some(key);
        if changed {
            self.panel.refresh();
        }
        changed || drives
    }
}

impl Files {
    fn handle(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        let zone = |s: &Files, x: f32, y: f32| s.zones.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, z)| z.clone());
        let modal = self.menu.is_some() || self.ask.is_some();
        match ev {
            Ev::Move(x, y) => {
                cx.cursor = Cursor::Default;
                if let Some(menu) = &mut self.menu {
                    menu.on = None;
                }
                if let Some((x0, y0, _, _)) = self.press {
                    if self.drag.is_none() && (x - x0).hypot(y - y0) > 8.0 * cx.scale {
                        let items: Vec<PathBuf> = self.panel.picked().into_iter().map(|e| e.path).collect();
                        if !items.is_empty() {
                            self.drag = Some((items, *x, *y));
                        }
                    }
                }
                // Out of the window: the compositor carries them on.
                if !area.contains(*x, *y) && self.bin().is_none() {
                    if let Some((paths, ..)) = self.drag.take() {
                        self.panel.drop = None;
                        self.press = None;
                        files::Clip { cut: true, paths }.drag();
                        crate::app::session_ask("drag");
                    }
                }
                if let Some(drag) = &mut self.drag {
                    (drag.1, drag.2) = (*x, *y);
                    self.panel.drop = self.target(*x, *y).map(|t| t.1);
                    cx.cursor = Cursor::Grabbing;
                    cx.redraw();
                }
                if let Some(band) = self.panel.band.as_mut() {
                    band.2 = *x;
                    band.3 = *y;
                    let (x0, y0) = (band.0.min(band.2), band.1.min(band.3));
                    let r = Rect::new(x0, y0, (band.2 - band.0).abs(), (band.3 - band.1).abs());
                    let base = self.band_base.clone();
                    self.panel.select_band(r, &base);
                    cx.redraw();
                }
            }
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                self.armed = zone(self, *x, *y);
                if self.armed.is_none() {
                    if modal {
                        // Beside the menu or the question: away with it.
                        self.menu = None;
                        self.ask = None;
                    } else {
                        self.click(cx, area, *x, *y);
                    }
                }
                cx.redraw();
            }
            Ev::Down { x, y, button } if *button == BTN_RIGHT && self.ask.is_none() && self.drag.is_none() => {
                self.menu = None;
                self.open_menu(area, cx.scale, *x, *y);
                cx.redraw();
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                if let Some(armed) = self.armed.take() {
                    if zone(self, *x, *y).as_ref() == Some(&armed) {
                        match armed {
                            Zone::Do(act) => self.act(act),
                            Zone::Row(i) => self.pick(i),
                            Zone::Yes => self.answer(),
                            Zone::No => self.ask = None,
                        }
                    }
                }
                let press = self.press.take();
                if self.drag.is_some() {
                    self.dropped(*x, *y, cx.ctrl);
                } else if let Some((_, _, vi, true)) = press {
                    let path = self.panel.click_with(vi, false, false);
                    self.open(path);
                }
                self.panel.band = None;
                cx.redraw();
            }
            Ev::Leave if self.drag.is_none() => {
                self.press = None;
                self.panel.drop = None;
            }
            Ev::DragOver(x, y) => {
                self.panel.drop = self.place_at(*x, *y).map(|t| t.1);
                cx.redraw();
            }
            Ev::Drop { x, y, files: items } => {
                let to = self.place_at(*x, *y).map(|t| t.0);
                self.panel.drop = None;
                if !items.is_empty() {
                    self.put(items.clone(), to.unwrap_or_else(|| self.panel.current.clone()), cx.ctrl);
                }
                cx.redraw();
            }
            Ev::Scroll { .. } if modal => {}
            Ev::Scroll { x, y, dy, .. } if files::layout_for(area, cx.scale).sidebar.contains(*x, *y) => {
                let layout = files::layout_for(area, cx.scale);
                let max = files::side_max(&self.panel, &layout);
                let next = (self.panel.side_scroll + dy * 48.0 * cx.scale).clamp(0.0, max);
                if next != self.panel.side_scroll {
                    self.panel.side_scroll = next;
                    cx.redraw();
                }
            }
            Ev::Scroll { dy, .. } => {
                // A finger sends fractions (48 px a notch) and is followed
                // exactly; a wheel notch goes further and glides.
                let finger = dy.abs() < 0.99;
                let p = &mut self.panel;
                p.scroll = (p.scroll + dy * if finger { 48.0 } else { 112.0 } * cx.scale).clamp(0.0, p.scroll_max);
                if finger {
                    p.drawn = p.scroll;
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }
}

fn action_width(ui: &mut Ui, text: &str) -> f32 {
    ui.text.measure(text, BOLD, 14.0 * ui.scale) + 58.0 * ui.scale
}

fn quote(p: &Path) -> String {
    leafy_core::proc::quote(&p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(dir: &Path) -> Files {
        let mut f = Files::new(Some(dir.to_path_buf()));
        f.area = Rect::new(0.0, 0.0, 1000.0, 700.0);
        let mut text = leafy_render::text::TextEngine::new(256);
        let (mut quads, mut scene) = (Vec::new(), leafy_render::Scene::default());
        files::paint(&mut f.panel, f.area, &leafy_core::theme::Theme::from_seed(Color::rgb(120, 90, 200), leafy_core::color::Mode::Dark, leafy_core::color::Variant::Expressive), &mut text, &mut quads, &mut scene, 1.0);
        f
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("leafy-win-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait(f: &mut Files) {
        while !f.jobs.is_empty() {
            f.poll_jobs();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn files_let_go_over_a_folder_move_into_it() {
        let dir = folder("drag");
        std::fs::create_dir(dir.join("box")).unwrap();
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        let mut f = window(&dir);
        let at = |f: &Files, name: &str| {
            let r = f.panel.rows.iter().find(|(_, vi)| f.panel.entries[f.panel.visible[*vi]].name == name).unwrap().0;
            (r.x + r.w * 0.5, r.y + r.h * 0.5)
        };
        let (bx, by) = at(&f, "box");
        // Onto itself: nothing.
        f.drag = Some((vec![dir.join("box")], bx, by));
        assert!(f.target(bx, by).is_none());
        let (nx, ny) = at(&f, "note.txt");
        f.drag = Some((vec![dir.join("note.txt")], bx, by));
        assert!(f.target(nx, ny).is_none(), "a file takes nothing in");
        f.dropped(bx, by, false);
        wait(&mut f);
        assert!(dir.join("box/note.txt").exists() && !dir.join("note.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_trash_asks_before_deleting_and_can_put_back() {
        let dir = folder("bin");
        let bin = dir.join(format!(".Trash-{}", std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap())));
        std::fs::create_dir_all(bin.join("files")).unwrap();
        std::fs::create_dir_all(bin.join("info")).unwrap();
        for n in ["a", "b"] {
            std::fs::write(bin.join("files").join(n), n).unwrap();
            std::fs::write(bin.join(format!("info/{n}.trashinfo")), format!("[Trash Info]\nPath=old/{n}\n")).unwrap();
        }
        let mut f = window(&bin.join("files"));
        assert_eq!(f.actions().len(), 1, "only Empty with nothing selected");
        f.panel.selected = Some(0);
        f.act(Act::Trash);
        assert!(f.ask.is_some() && bin.join("files/a").exists());
        f.ask = None;
        f.act(Act::Restore);
        wait(&mut f);
        assert_eq!(std::fs::read(dir.join("old/a")).unwrap(), b"a");
        assert!(!bin.join("info/a.trashinfo").exists());
        f.sounds.enabled = false;
        f.act(Act::Empty);
        f.answer();
        wait(&mut f);
        assert!(f.panel.entries.is_empty() && !bin.join("info/b.trashinfo").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
