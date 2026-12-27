//! StatusNotifierItem host (Glitter had Quickshell's `SystemTray`): the
//! icons apps put in the bar, and their `com.canonical.dbusmenu` menus.
//!
//! When nobody else does, LeafyUI also is the `org.kde.StatusNotifierWatcher`
//! the apps register with; nested in another desktop it only registers as a
//! host with that desktop's watcher.
//!
//! Two threads, so nothing polls: the bus thread blocks on its connection
//! (registrations, item signals, re-reading an item's properties); the
//! command thread blocks on the shell's requests and makes the calls they
//! need (Activate, menus) on a second connection. Both hand results to the
//! compositor over one channel and wake its loop.

use leafy_core::dbus::{Connection, Message, MessageType, Sender, Value, NAME_DO_NOT_QUEUE, NAME_PRIMARY_OWNER};
use leafy_shell::tray::{MenuItem, Request, Status, Toggle, TrayItem};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const PROPS: &str = "org.freedesktop.DBus.Properties";
/// An app that does not answer within this is skipped, not waited for.
const CALL_TIMEOUT: Duration = Duration::from_millis(1500);

enum Event {
    Item(TrayItem),
    Remove(String),
    /// Item key, parent id (0: the whole menu), entries.
    Menu(String, i32, Vec<MenuItem>),
}

pub struct Host {
    events: mpsc::Receiver<Event>,
    commands: mpsc::Sender<Request>,
}

impl Host {
    pub fn start(waker: Arc<dyn Fn() + Send + Sync>) -> Option<Host> {
        let bus = match Connection::session() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("leafyui: tray off, no session bus: {err}");
                return None;
            }
        };
        let calls = Connection::session().ok()?;
        let (tx, events) = mpsc::channel();
        let (commands, rx) = mpsc::channel();
        let (tx2, waker2) = (tx.clone(), waker.clone());
        std::thread::Builder::new().name("leafy-tray".into()).spawn(move || serve(bus, tx, waker)).ok()?;
        std::thread::Builder::new().name("leafy-tray-calls".into()).spawn(move || run_commands(calls, rx, tx2, waker2)).ok()?;
        Some(Host { events, commands })
    }

    /// Items and menus to the shell, the shell's requests to the apps.
    /// `true` when the tray changed.
    pub fn poll(&self, shell: &mut leafy_shell::Shell) -> bool {
        for request in shell.tray.requests.drain(..) {
            let _ = self.commands.send(request);
        }
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed = true;
            match event {
                Event::Item(item) => shell.tray.upsert(item),
                Event::Remove(key) => shell.tray.remove(&key),
                Event::Menu(key, parent, items) => shell.tray.set_menu(&key, parent, items),
            }
        }
        changed
    }
}

/// "bus/path" → (bus, path).
fn split_key(key: &str) -> (&str, &str) {
    match key.find('/') {
        Some(i) => (&key[..i], &key[i..]),
        None => (key, "/StatusNotifierItem"),
    }
}

struct Known {
    /// Unique name of the connection that owns the item (signals come
    /// from it).
    owner: String,
}

fn serve(mut conn: Connection, tx: mpsc::Sender<Event>, waker: Arc<dyn Fn() + Send + Sync>) {
    let bus = conn.sender();
    let watcher = matches!(conn.request_name(WATCHER, NAME_DO_NOT_QUEUE), Ok(NAME_PRIMARY_OWNER));
    let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
    let _ = conn.request_name(&host, NAME_DO_NOT_QUEUE);
    for rule in [
        format!("type='signal',interface='{ITEM_IFACE}'"),
        "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged'".to_string(),
        format!("type='signal',interface='{WATCHER}'"),
    ] {
        let _ = conn.add_match(&rule);
    }
    let mut items: HashMap<String, Known> = HashMap::new();
    // Registered with us as the watcher, in order.
    let mut registered: Vec<String> = Vec::new();
    if !watcher {
        let _ = conn.call_timeout(WATCHER, WATCHER_PATH, WATCHER, "RegisterStatusNotifierHost", vec![Value::str(host.as_str())], CALL_TIMEOUT);
        if let Ok(v) = conn.get_property(WATCHER, WATCHER_PATH, WATCHER, "RegisteredStatusNotifierItems") {
            for key in v.as_strings() {
                add(&mut conn, &mut items, &tx, &key);
            }
            waker();
        }
    }
    loop {
        let msg = match conn.recv() {
            Ok(m) => m,
            Err(err) => {
                eprintln!("leafyui: tray stopped: {err}");
                return;
            }
        };
        let member = msg.member.as_deref().unwrap_or("");
        match msg.kind {
            MessageType::MethodCall if watcher => {
                let added = serve_watcher(&bus, &msg, &mut registered);
                if let Some(key) = added {
                    add(&mut conn, &mut items, &tx, &key);
                    waker();
                }
            }
            MessageType::Signal => {
                let iface = msg.interface.as_deref().unwrap_or("");
                if iface == ITEM_IFACE {
                    // NewIcon, NewTitle, NewStatus, NewToolTip…: read it again.
                    let sender = msg.sender.as_deref().unwrap_or("");
                    let path = msg.path.as_deref().unwrap_or("");
                    let key = items.iter().find(|(k, v)| v.owner == sender && split_key(k).1 == path).map(|(k, _)| k.clone());
                    if let Some(key) = key {
                        if let Some(item) = fetch(&mut conn, &key) {
                            let _ = tx.send(Event::Item(item));
                            waker();
                        }
                    }
                } else if iface == WATCHER && !watcher {
                    let Some(key) = msg.arg(0).and_then(Value::as_str).map(str::to_string) else { continue };
                    match member {
                        "StatusNotifierItemRegistered" => add(&mut conn, &mut items, &tx, &key),
                        "StatusNotifierItemUnregistered" => {
                            items.remove(&key);
                            let _ = tx.send(Event::Remove(key));
                        }
                        _ => continue,
                    }
                    waker();
                } else if member == "NameOwnerChanged" {
                    let name = msg.arg(0).and_then(Value::as_str).unwrap_or("");
                    let new = msg.arg(2).and_then(Value::as_str).unwrap_or("");
                    if !new.is_empty() {
                        continue;
                    }
                    let gone: Vec<String> = items.iter().filter(|(k, v)| v.owner == name || split_key(k).0 == name).map(|(k, _)| k.clone()).collect();
                    for key in gone {
                        items.remove(&key);
                        if watcher {
                            registered.retain(|r| *r != key);
                            let _ = bus.emit(WATCHER_PATH, WATCHER, "StatusNotifierItemUnregistered", vec![Value::str(key.as_str())]);
                        }
                        let _ = tx.send(Event::Remove(key));
                        waker();
                    }
                }
            }
            _ => {}
        }
    }
}

/// A new item: who owns it, then its properties.
fn add(conn: &mut Connection, items: &mut HashMap<String, Known>, tx: &mpsc::Sender<Event>, key: &str) {
    let (name, _) = split_key(key);
    let owner = if name.starts_with(':') {
        name.to_string()
    } else {
        conn.call_timeout("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner", vec![Value::str(name)], CALL_TIMEOUT)
            .ok()
            .and_then(|m| m.arg(0).and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| name.to_string())
    };
    items.insert(key.to_string(), Known { owner });
    if let Some(item) = fetch(conn, key) {
        let _ = tx.send(Event::Item(item));
    }
}

/// The watcher's methods and properties. Returns a newly registered item.
fn serve_watcher(bus: &Sender, msg: &Message, registered: &mut Vec<String>) -> Option<String> {
    let member = msg.member.as_deref().unwrap_or("");
    let iface = msg.interface.as_deref().unwrap_or(WATCHER);
    let sender = msg.sender.clone().unwrap_or_default();
    match (iface, member) {
        (WATCHER, "RegisterStatusNotifierItem") => {
            let service = msg.arg(0).and_then(Value::as_str).unwrap_or("").to_string();
            // libappindicator sends its object path, KDE apps a bus name.
            let key = if service.starts_with('/') {
                format!("{sender}{service}")
            } else if service.is_empty() {
                format!("{sender}/StatusNotifierItem")
            } else {
                format!("{service}/StatusNotifierItem")
            };
            // Reply first: the app may wait for it before answering us.
            let _ = bus.reply(msg, vec![]);
            if registered.contains(&key) {
                return None;
            }
            registered.push(key.clone());
            let _ = bus.emit(WATCHER_PATH, WATCHER, "StatusNotifierItemRegistered", vec![Value::str(key.as_str())]);
            Some(key)
        }
        (WATCHER, "RegisterStatusNotifierHost") => {
            let _ = bus.reply(msg, vec![]);
            let _ = bus.emit(WATCHER_PATH, WATCHER, "StatusNotifierHostRegistered", vec![]);
            None
        }
        (PROPS, "Get") => {
            let name = msg.arg(1).and_then(Value::as_str).unwrap_or("");
            match watcher_property(name, registered) {
                Some(v) => {
                    let _ = bus.reply(msg, vec![Value::variant(v)]);
                }
                None => {
                    let _ = bus.error(msg, "org.freedesktop.DBus.Error.UnknownProperty", name);
                }
            }
            None
        }
        (PROPS, "GetAll") => {
            let pairs = ["RegisteredStatusNotifierItems", "IsStatusNotifierHostRegistered", "ProtocolVersion"]
                .iter()
                .filter_map(|n| watcher_property(n, registered).map(|v| (*n, Value::variant(v))))
                .collect();
            let _ = bus.reply(msg, vec![Value::dict_sv(pairs)]);
            None
        }
        ("org.freedesktop.DBus.Introspectable", "Introspect") => {
            let _ = bus.reply(msg, vec![Value::str(WATCHER_XML)]);
            None
        }
        ("org.freedesktop.DBus.Peer", "Ping") => {
            let _ = bus.reply(msg, vec![]);
            None
        }
        _ => {
            let _ = bus.error(msg, "org.freedesktop.DBus.Error.UnknownMethod", member);
            None
        }
    }
}

fn watcher_property(name: &str, registered: &[String]) -> Option<Value> {
    Some(match name {
        "RegisteredStatusNotifierItems" => Value::str_array(registered),
        "IsStatusNotifierHostRegistered" => Value::Bool(true),
        "ProtocolVersion" => Value::I32(0),
        _ => return None,
    })
}

/// An item's properties (`GetAll`), as the shell's `TrayItem`.
fn fetch(conn: &mut Connection, key: &str) -> Option<TrayItem> {
    let (name, path) = split_key(key);
    let reply = conn.call_timeout(name, path, PROPS, "GetAll", vec![Value::str(ITEM_IFACE)], CALL_TIMEOUT).ok()?;
    let props = reply.arg(0)?;
    let s = |k: &str| props.dict_get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let status = Status::parse(&s("Status"));
    // Asking for attention: its attention icon, when it has one.
    let mut icon = s("IconName");
    let mut pixmap_key = "IconPixmap";
    if status == Status::NeedsAttention {
        if !s("AttentionIconName").is_empty() {
            icon = s("AttentionIconName");
        } else if props.dict_get("AttentionIconPixmap").is_some() {
            pixmap_key = "AttentionIconPixmap";
        }
    }
    let theme_path = s("IconThemePath");
    if !icon.is_empty() && !icon.starts_with('/') && !theme_path.is_empty() {
        if let Some(found) = find_in_theme_path(Path::new(&theme_path), &icon) {
            icon = found;
        }
    }
    let pixmap = props.dict_get(pixmap_key).and_then(parse_pixmaps).and_then(|sizes| leafy_shell::tray::pixmap_to_image(&sizes, 56)).map(Arc::new);
    let menu = props.dict_get("Menu").and_then(Value::as_str).unwrap_or("");
    let mut title = s("Title");
    if title.is_empty() {
        // The tooltip's title, then the id.
        title = props
            .dict_get("ToolTip")
            .and_then(Value::as_struct)
            .and_then(|f| f.get(2))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
    }
    Some(TrayItem {
        key: key.to_string(),
        id: s("Id"),
        title,
        icon,
        pixmap,
        status,
        item_is_menu: props.dict_get("ItemIsMenu").and_then(Value::as_bool).unwrap_or(false),
        has_menu: !menu.is_empty() && menu != "/",
    })
}

/// An app's own icon folder (`IconThemePath`): flat or a hicolor-style tree.
fn find_in_theme_path(dir: &Path, name: &str) -> Option<String> {
    for ext in ["png", "svg", "xpm"] {
        let flat = dir.join(format!("{name}.{ext}"));
        if flat.is_file() {
            return Some(flat.to_string_lossy().into_owned());
        }
    }
    let theme = dir.join("hicolor");
    let base = if theme.is_dir() { theme } else { dir.to_path_buf() };
    let mut best: Option<(u32, String)> = None;
    for size in std::fs::read_dir(&base).ok()?.flatten() {
        let px: u32 = size.file_name().to_string_lossy().split('x').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        for ext in ["png", "svg"] {
            let file = size.path().join("apps").join(format!("{name}.{ext}"));
            if file.is_file() {
                let rank = if ext == "svg" { 1000 } else { px };
                if best.as_ref().is_none_or(|(r, _)| rank > *r && (*r < 48 || rank <= 64 || ext == "svg")) {
                    best = Some((rank, file.to_string_lossy().into_owned()));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// `a(iiay)` → (width, height, ARGB bytes).
fn parse_pixmaps(v: &Value) -> Option<Vec<(i32, i32, Vec<u8>)>> {
    let list = v.as_array()?;
    let mut out = Vec::new();
    for entry in list {
        let f = entry.as_struct()?;
        let (w, h) = (f.first()?.as_i64()? as i32, f.get(1)?.as_i64()? as i32);
        let bytes = f.get(2)?.as_array()?.iter().filter_map(|b| match b {
            Value::Byte(x) => Some(*x),
            _ => None,
        });
        out.push((w, h, bytes.collect()));
    }
    Some(out)
}

fn run_commands(mut conn: Connection, rx: mpsc::Receiver<Request>, tx: mpsc::Sender<Event>, waker: Arc<dyn Fn() + Send + Sync>) {
    // Each item's menu object, looked up once.
    let mut menus: HashMap<String, String> = HashMap::new();
    while let Ok(request) = rx.recv() {
        match request {
            Request::Activate { key, x, y } => {
                let (name, path) = split_key(&key);
                let ok = conn.call_timeout(name, path, ITEM_IFACE, "Activate", vec![Value::I32(x), Value::I32(y)], CALL_TIMEOUT);
                if ok.is_err() {
                    // Apps without a main action show their menu instead.
                    let _ = conn.call_timeout(name, path, ITEM_IFACE, "ContextMenu", vec![Value::I32(x), Value::I32(y)], CALL_TIMEOUT);
                }
            }
            Request::Secondary { key, x, y } => {
                let (name, path) = split_key(&key);
                let _ = conn.call_timeout(name, path, ITEM_IFACE, "SecondaryActivate", vec![Value::I32(x), Value::I32(y)], CALL_TIMEOUT);
            }
            Request::OpenMenu { key } => {
                let entries = menu_object(&mut conn, &mut menus, &key).map(|path| {
                    let (name, _) = split_key(&key);
                    let _ = conn.call_timeout(name, &path, MENU_IFACE, "AboutToShow", vec![Value::I32(0)], CALL_TIMEOUT);
                    layout(&mut conn, name, &path, 0)
                });
                let _ = tx.send(Event::Menu(key, 0, entries.unwrap_or_default()));
                waker();
            }
            Request::SubMenu { key, id } => {
                if let Some(path) = menu_object(&mut conn, &mut menus, &key) {
                    let (name, _) = split_key(&key);
                    let _ = conn.call_timeout(name, &path, MENU_IFACE, "AboutToShow", vec![Value::I32(id)], CALL_TIMEOUT);
                    let entries = layout(&mut conn, name, &path, id);
                    let _ = tx.send(Event::Menu(key, id, entries));
                    waker();
                }
            }
            Request::MenuEvent { key, id } => {
                if let Some(path) = menu_object(&mut conn, &mut menus, &key) {
                    let (name, _) = split_key(&key);
                    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
                    let _ = conn.call_timeout(
                        name,
                        &path,
                        MENU_IFACE,
                        "Event",
                        vec![Value::I32(id), Value::str("clicked"), Value::variant(Value::I32(0)), Value::U32(stamp)],
                        CALL_TIMEOUT,
                    );
                }
            }
        }
    }
}

fn menu_object(conn: &mut Connection, menus: &mut HashMap<String, String>, key: &str) -> Option<String> {
    if let Some(path) = menus.get(key) {
        return Some(path.clone());
    }
    let (name, path) = split_key(key);
    let menu = conn.get_property(name, path, ITEM_IFACE, "Menu").ok()?.as_str()?.to_string();
    if menu.is_empty() || menu == "/" {
        return None;
    }
    menus.insert(key.to_string(), menu.clone());
    Some(menu)
}

/// `GetLayout(parent, -1, [])` → the entries under `parent`.
fn layout(conn: &mut Connection, name: &str, path: &str, parent: i32) -> Vec<MenuItem> {
    let props = Value::Array("s".into(), Vec::new());
    let Ok(reply) = conn.call_timeout(name, path, MENU_IFACE, "GetLayout", vec![Value::I32(parent), Value::I32(-1), props], CALL_TIMEOUT) else {
        return Vec::new();
    };
    reply.arg(1).and_then(parse_node).map(|root| root.children).unwrap_or_default()
}

/// `(ia{sv}av)` → a menu entry and its children.
fn parse_node(v: &Value) -> Option<MenuItem> {
    let f = v.as_struct()?;
    let id = f.first()?.as_i64()? as i32;
    let props = f.get(1)?;
    let prop = |k: &str| props.dict_get(k);
    let label = prop("label").and_then(Value::as_str).map(MenuItem::clean_label).unwrap_or_default();
    let separator = prop("type").and_then(Value::as_str) == Some("separator");
    let state = prop("toggle-state").and_then(Value::as_i64).unwrap_or(-1) == 1;
    let toggle = match prop("toggle-type").and_then(Value::as_str) {
        Some("checkmark") => Toggle::Check(state),
        Some("radio") => Toggle::Radio(state),
        _ => Toggle::None,
    };
    let children: Vec<MenuItem> = f.get(2).and_then(Value::as_array).map(|c| c.iter().filter_map(parse_node).collect()).unwrap_or_default();
    let submenu = prop("children-display").and_then(Value::as_str) == Some("submenu") || !children.is_empty();
    Some(MenuItem {
        id,
        label,
        enabled: prop("enabled").and_then(Value::as_bool).unwrap_or(true),
        visible: prop("visible").and_then(Value::as_bool).unwrap_or(true),
        separator,
        toggle,
        submenu,
        children,
    })
}

const WATCHER_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
    <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
    <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
    <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
    <property name="ProtocolVersion" type="i" access="read"/>
    <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
    <signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
    <signal name="StatusNotifierHostRegistered"/>
  </interface>
</node>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_split_into_bus_and_path() {
        assert_eq!(split_key(":1.42/org/ayatana/NotificationItem/x"), (":1.42", "/org/ayatana/NotificationItem/x"));
        assert_eq!(split_key("org.kde.StatusNotifierItem-1-1"), ("org.kde.StatusNotifierItem-1-1", "/StatusNotifierItem"));
    }

    #[test]
    fn menu_layouts_parse_labels_toggles_and_submenus() {
        let dict = |pairs: Vec<(&str, Value)>| Value::dict_sv(pairs.into_iter().map(|(k, v)| (k, Value::variant(v))).collect());
        let leaf = Value::Struct(vec![Value::I32(3), dict(vec![("label", Value::str("_Quit")), ("toggle-type", Value::str("checkmark")), ("toggle-state", Value::I32(1))]), Value::Array("v".into(), vec![])]);
        let sep = Value::Struct(vec![Value::I32(4), dict(vec![("type", Value::str("separator"))]), Value::Array("v".into(), vec![])]);
        let root = Value::Struct(vec![Value::I32(0), dict(vec![]), Value::Array("v".into(), vec![Value::variant(leaf), Value::variant(sep)])]);
        let node = parse_node(&root).unwrap();
        assert!(node.submenu);
        assert_eq!(node.children.len(), 2);
        assert_eq!(node.children[0].label, "Quit");
        assert_eq!(node.children[0].toggle, Toggle::Check(true));
        assert!(node.children[1].separator);
    }
}
