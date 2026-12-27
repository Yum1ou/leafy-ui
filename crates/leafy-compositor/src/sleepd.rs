//! Sleep, through logind: the session is locked before the computer sleeps
//! (whoever asked: the menu, the lid, a timer), and while something plays a
//! closed lid only locks and turns the screen off.

use leafy_core::dbus::{Connection, Value};
use std::os::fd::OwnedFd;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

const LOGIND: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

pub(crate) struct Sleep {
    events: mpsc::Receiver<()>,
    /// Our hold on the lid switch while music plays.
    lid: Arc<Mutex<Option<OwnedFd>>>,
    holding: bool,
}

fn inhibit(conn: &mut Connection, what: &str, mode: &str) -> Option<OwnedFd> {
    let body = vec![Value::str(what), Value::str("LeafyUI"), Value::str("Locks the session first"), Value::str(mode)];
    match conn.call_with_fds(LOGIND, PATH, MANAGER, "Inhibit", body, Duration::from_secs(5)) {
        Ok((_, fds)) => fds.into_iter().next(),
        Err(e) => {
            eprintln!("leafyui: logind: {e}");
            None
        }
    }
}

impl Sleep {
    pub(crate) fn start(waker: impl Fn() + Send + 'static) -> Option<Sleep> {
        let mut conn = Connection::system().ok()?;
        conn.add_match(&format!("type='signal',sender='{LOGIND}',interface='{MANAGER}',member='PrepareForSleep'")).ok()?;
        let mut hold = inhibit(&mut conn, "sleep", "delay");
        let (tx, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("leafy-sleep".into())
            .spawn(move || {
                while let Ok(msg) = conn.recv() {
                    if !msg.is_signal(MANAGER, "PrepareForSleep") {
                        continue;
                    }
                    if msg.arg(0).and_then(Value::as_bool) == Some(true) {
                        if tx.send(()).is_err() {
                            return;
                        }
                        waker();
                        // Time for the locked picture to reach the screen.
                        std::thread::sleep(Duration::from_millis(600));
                        hold = None;
                    } else if hold.is_none() {
                        hold = inhibit(&mut conn, "sleep", "delay");
                    }
                }
            })
            .ok()?;
        Some(Sleep { events, lid: Arc::default(), holding: false })
    }

    /// The computer is about to sleep.
    pub(crate) fn going(&self) -> bool {
        self.events.try_iter().count() > 0
    }

    /// Take the lid switch over from logind, or give it back.
    pub(crate) fn hold_lid(&mut self, on: bool) {
        if on == self.holding {
            return;
        }
        self.holding = on;
        let lid = self.lid.clone();
        // On a thread: logind may take its time. One lock keeps the order.
        std::thread::spawn(move || {
            let Ok(mut lid) = lid.lock() else { return };
            *lid = if on { Connection::system().ok().and_then(|mut c| inhibit(&mut c, "handle-lid-switch", "block")) } else { None };
        });
    }

    pub(crate) fn holds_lid(&self) -> bool {
        self.holding
    }
}
