//! `org.freedesktop.Notifications` server (Glitter had Quickshell's
//! `NotificationServer`): apps' notifications become shell toasts and list
//! entries; dismissing one or picking an action goes back as the D-Bus
//! signal the app waits for.
//!
//! One thread blocks on the bus and hands notifications over a channel; the
//! compositor drains it on its tick (the waker makes that tick come now).

use leafy_core::dbus::{Connection, Message, Sender, Value, NAME_DO_NOT_QUEUE, NAME_PRIMARY_OWNER};
use leafy_shell::notify::{Notification, CLOSED_BY_CALL, TOAST_TIME};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";

enum Event {
    Notify(Notification),
    Close(u32),
}

pub struct Daemon {
    events: mpsc::Receiver<Event>,
    bus: Sender,
}

impl Daemon {
    /// Own the name on the session bus and start serving. `None` when there
    /// is no bus or another notification daemon already runs (e.g. LeafyUI
    /// nested inside another desktop).
    pub fn start(waker: Box<dyn Fn() + Send>) -> Option<Daemon> {
        let mut conn = match Connection::session() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("leafyui: notifications off, no session bus: {err}");
                return None;
            }
        };
        match conn.request_name(NAME, NAME_DO_NOT_QUEUE) {
            Ok(NAME_PRIMARY_OWNER) => {}
            Ok(_) => {
                eprintln!("leafyui: another notification daemon is running; not replacing it");
                return None;
            }
            Err(err) => {
                eprintln!("leafyui: cannot own {NAME}: {err}");
                return None;
            }
        }
        let bus = conn.sender();
        let (tx, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("leafy-notifyd".into())
            .spawn(move || serve(conn, tx, waker))
            .ok()?;
        Some(Daemon { events, bus })
    }

    /// Hand new notifications to the shell. Returns `true` when something
    /// changed on screen.
    pub fn poll(&self, shell: &mut leafy_shell::Shell) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed = true;
            match event {
                Event::Notify(n) => {
                    shell.push_notification(n);
                }
                Event::Close(id) => shell.close_notification(id, CLOSED_BY_CALL),
            }
        }
        changed
    }

    pub fn closed(&self, id: u32, reason: u32) {
        let _ = self.bus.emit(PATH, IFACE, "NotificationClosed", vec![Value::U32(id), Value::U32(reason)]);
    }

    pub fn action(&self, id: u32, key: &str) {
        let _ = self.bus.emit(PATH, IFACE, "ActionInvoked", vec![Value::U32(id), Value::str(key)]);
    }
}

fn serve(mut conn: Connection, tx: mpsc::Sender<Event>, waker: Box<dyn Fn() + Send>) {
    let bus = conn.sender();
    let mut next_id: u32 = 1;
    loop {
        let msg = match conn.recv() {
            Ok(m) => m,
            Err(err) => {
                eprintln!("leafyui: notification daemon stopped: {err}");
                return;
            }
        };
        if msg.is_signal("org.freedesktop.DBus", "NameLost") && msg.arg(0).and_then(Value::as_str) == Some(NAME) {
            eprintln!("leafyui: lost {NAME} to another daemon");
            return;
        }
        if msg.kind != leafy_core::dbus::MessageType::MethodCall {
            continue;
        }
        let member = msg.member.as_deref().unwrap_or("");
        let iface = msg.interface.as_deref().unwrap_or(IFACE);
        let result = match (iface, member) {
            (IFACE, "Notify") => match parse_notify(&msg, &mut next_id) {
                Some(n) => {
                    let id = n.id;
                    let _ = tx.send(Event::Notify(n));
                    waker();
                    bus.reply(&msg, vec![Value::U32(id)])
                }
                None => bus.error(&msg, "org.freedesktop.DBus.Error.InvalidArgs", "Notify expects (susssasa{sv}i)"),
            },
            (IFACE, "CloseNotification") => {
                if let Some(id) = msg.arg(0).and_then(Value::as_i64) {
                    let _ = tx.send(Event::Close(id as u32));
                    waker();
                }
                bus.reply(&msg, vec![])
            }
            (IFACE, "GetCapabilities") => {
                bus.reply(&msg, vec![Value::str_array(&["body", "actions", "icon-static", "persistence"])])
            }
            (IFACE, "GetServerInformation") => bus.reply(
                &msg,
                vec![Value::str("LeafyUI"), Value::str("LeafyUI"), Value::str(leafy_core::VERSION), Value::str("1.2")],
            ),
            ("org.freedesktop.DBus.Peer", "Ping") => bus.reply(&msg, vec![]),
            ("org.freedesktop.DBus.Introspectable", "Introspect") => bus.reply(&msg, vec![Value::str(INTROSPECT)]),
            _ => bus.error(&msg, "org.freedesktop.DBus.Error.UnknownMethod", &format!("no method {iface}.{member}")),
        };
        if result.is_err() {
            return;
        }
    }
}

/// `Notify(s app_name, u replaces_id, s app_icon, s summary, s body,
/// as actions, a{sv} hints, i expire_timeout) → u id`.
fn parse_notify(msg: &Message, next_id: &mut u32) -> Option<Notification> {
    let app = msg.arg(0)?.as_str()?.to_string();
    let replaces = msg.arg(1)?.as_i64()? as u32;
    let app_icon = msg.arg(2)?.as_str()?.to_string();
    let title = msg.arg(3)?.as_str()?.to_string();
    let body = msg.arg(4)?.as_str()?.to_string();
    let flat = msg.arg(5)?.as_strings();
    let hints = msg.arg(6)?;
    let timeout = msg.arg(7)?.as_i64()?;
    let id = if replaces != 0 {
        replaces
    } else {
        let id = *next_id;
        // Never 0 and never in the shell's own id range.
        *next_id = if *next_id >= leafy_shell::notify::INTERNAL_ID_BASE - 1 { 1 } else { *next_id + 1 };
        id
    };
    let hint_str = |k: &str| hints.dict_get(k).and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty());
    let icon = Some(app_icon)
        .filter(|s| !s.is_empty())
        .or_else(|| hint_str("image-path"))
        .or_else(|| hint_str("image_path"))
        .or_else(|| hint_str("desktop-entry"))
        .unwrap_or_default();
    let icon = icon.strip_prefix("file://").map(str::to_string).unwrap_or(icon);
    let urgency = hints.dict_get("urgency").and_then(Value::as_i64).unwrap_or(1).clamp(0, 2) as u8;
    let ttl = match timeout {
        _ if urgency >= 2 => None,
        0 => None,
        t if t > 0 => Some(Duration::from_millis(t as u64)),
        _ => Some(TOAST_TIME),
    };
    let actions = flat.chunks(2).filter(|p| p.len() == 2).map(|p| (p[0].clone(), p[1].clone())).collect();
    Some(Notification {
        id,
        app,
        icon,
        title,
        body,
        actions,
        urgency,
        resident: hints.dict_get("resident").and_then(Value::as_bool).unwrap_or(false),
        created: Instant::now(),
        ttl,
    })
}

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/>
      <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/>
    </method>
    <method name="CloseNotification"><arg type="u" direction="in"/></method>
    <method name="GetCapabilities"><arg type="as" direction="out"/></method>
    <method name="GetServerInformation">
      <arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/>
    </method>
    <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
    <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
  </interface>
</node>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn notify_call(replaces: u32, timeout: i32, hints: Vec<(&str, Value)>) -> Message {
        let mut m = Message::method_call(
            NAME,
            PATH,
            IFACE,
            "Notify",
            vec![
                Value::str("Firefox"),
                Value::U32(replaces),
                Value::str(""),
                Value::str("Download finished"),
                Value::str("<b>file.zip</b>"),
                Value::str_array(&["default", "Open", "show", "Show in folder"]),
                Value::dict_sv(hints),
                Value::I32(timeout),
            ],
        );
        m.serial = 3;
        m
    }

    #[test]
    fn notify_arguments_map_to_a_shell_notification() {
        let mut next = 1;
        let n = parse_notify(&notify_call(0, -1, vec![("desktop-entry", Value::str("firefox"))]), &mut next).unwrap();
        assert_eq!((n.id, next), (1, 2));
        assert_eq!(n.app, "Firefox");
        assert_eq!(n.icon, "firefox");
        assert_eq!(n.actions, vec![("default".into(), "Open".into()), ("show".into(), "Show in folder".into())]);
        assert_eq!(n.ttl, Some(TOAST_TIME));
        let r = parse_notify(&notify_call(1, 0, vec![("urgency", Value::Byte(1))]), &mut next).unwrap();
        assert_eq!(r.id, 1, "replaces_id keeps the id");
        assert_eq!(r.ttl, None, "timeout 0 = stays until dismissed");
        let c = parse_notify(&notify_call(0, 3000, vec![("urgency", Value::Byte(2))]), &mut next).unwrap();
        assert_eq!(c.ttl, None, "critical never times out");
        let t = parse_notify(&notify_call(0, 3000, vec![("image-path", Value::str("file:///tmp/a.png"))]), &mut next).unwrap();
        assert_eq!(t.ttl, Some(Duration::from_secs(3)));
        assert_eq!(t.icon, "/tmp/a.png");
    }

    #[test]
    fn serves_a_real_notify_call_over_the_bus() {
        // Uses a private bus name so it never fights the desktop's daemon.
        let Ok(mut server) = Connection::session() else { return };
        let name = format!("org.leafyui.NotifyTest{}", std::process::id());
        assert_eq!(server.request_name(&name, NAME_DO_NOT_QUEUE).unwrap(), NAME_PRIMARY_OWNER);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || serve(server, tx, Box::new(|| {})));
        let mut client = Connection::session().unwrap();
        let mut call = notify_call(0, -1, vec![]);
        call.destination = Some(name.clone());
        let reply = client.call(&name, PATH, IFACE, "Notify", call.body.clone()).unwrap();
        assert_eq!(reply.arg(0).and_then(Value::as_i64), Some(1));
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Notify(n) => assert_eq!(n.title, "Download finished"),
            Event::Close(_) => panic!("expected a notification"),
        }
        let caps = client.call(&name, PATH, IFACE, "GetCapabilities", vec![]).unwrap();
        assert!(caps.arg(0).unwrap().as_strings().contains(&"actions".to_string()));
        assert!(client.call(&name, PATH, IFACE, "Bogus", vec![]).is_err());
    }
}
