//! The session's polkit agent: when an app asks for an administrator's
//! right (time zone, mounting, `pkexec`…), polkitd calls here, the shell
//! shows the password dialog (`leafy_shell::auth`) and polkit's own helper
//! checks the password through PAM. This process decides nothing.
//!
//! One thread serves the bus, one works through the requests; a request
//! waits for the one before it.

use leafy_core::dbus::{Connection, Message, MessageType, Sender as Bus, Value};
use leafy_shell::auth::{Answer, Event};
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_IFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT_IFACE: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
const PATH: &str = "/org/leafyui/PolicyKit1/AuthenticationAgent";
/// Tries before the request is refused.
const TRIES: usize = 3;

type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct Agent {
    events: mpsc::Receiver<Event>,
}

struct Request {
    call: Message,
    id: u32,
    message: String,
    cookie: String,
    user: String,
}

impl Agent {
    /// Register for this session. `None` when there is no polkit or another
    /// agent already serves the session (LeafyUI nested in a desktop).
    pub fn start(shell: &mut leafy_shell::Shell, waker: Waker) -> Option<Agent> {
        let mut conn = Connection::system().map_err(|e| eprintln!("leafyui: no polkit agent, no system bus: {e}")).ok()?;
        if let Err(e) = register(&mut conn) {
            eprintln!("leafyui: not the polkit agent: {e}");
            return None;
        }
        let _ = conn.add_match(&format!("type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{POLKIT}'"));
        let (events_tx, events) = mpsc::channel();
        let (answers_tx, answers) = mpsc::channel();
        let (requests_tx, requests) = mpsc::channel();
        let gone = Arc::new(Mutex::new(HashSet::new()));
        let bus = conn.sender();
        let cancelled = gone.clone();
        let say = move |e| {
            let _ = events_tx.send(e);
            waker();
        };
        std::thread::Builder::new().name("leafy-polkit".into()).spawn(move || serve(conn, requests_tx, cancelled)).ok()?;
        std::thread::Builder::new().name("leafy-polkit-auth".into()).spawn(move || work(bus, requests, answers, gone, say)).ok()?;
        shell.auth.connect(answers_tx);
        Some(Agent { events })
    }

    /// Hand the dialog's news to the shell; `true` when there was some.
    pub fn poll(&self, shell: &mut leafy_shell::Shell) -> bool {
        let mut changed = false;
        while let Ok(e) = self.events.try_recv() {
            changed = true;
            shell.auth_event(e);
        }
        changed
    }
}

/// Whom the agent serves: this login session, or for a test the one process
/// `LEAFY_POLKIT_PID`.
fn subject() -> Option<Value> {
    if let Some(pid) = std::env::var("LEAFY_POLKIT_PID").ok().and_then(|p| p.parse::<u32>().ok()) {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let start: u64 = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
        let details = Value::dict_sv(vec![("pid", Value::U32(pid)), ("start-time", Value::U64(start))]);
        return Some(Value::Struct(vec![Value::str("unix-process"), details]));
    }
    let session = std::env::var("XDG_SESSION_ID").ok().filter(|s| !s.is_empty()).or_else(|| std::fs::read_to_string("/proc/self/sessionid").ok().map(|s| s.trim().to_string()))?;
    Some(Value::Struct(vec![Value::str("unix-session"), Value::dict_sv(vec![("session-id", Value::str(session))])]))
}

fn register(conn: &mut Connection) -> io::Result<()> {
    let subject = subject().ok_or_else(|| io::Error::other("no login session"))?;
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).unwrap_or_else(|| "C".into());
    conn.call(POLKIT, AUTHORITY, AUTHORITY_IFACE, "RegisterAuthenticationAgent", vec![subject, Value::str(locale), Value::str(PATH)]).map(|_| ())
}

fn serve(mut conn: Connection, requests: mpsc::Sender<Request>, gone: Arc<Mutex<HashSet<String>>>) {
    let bus = conn.sender();
    let mut next = 0u32;
    loop {
        let msg = match conn.recv() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("leafyui: polkit agent stopped: {e}");
                return;
            }
        };
        if msg.is_signal("org.freedesktop.DBus", "NameOwnerChanged") {
            // polkitd restarted and forgot its agents.
            if msg.arg(0).and_then(Value::as_str) == Some(POLKIT) && msg.arg(2).and_then(Value::as_str).is_some_and(|o| !o.is_empty()) {
                if let Err(e) = register(&mut conn) {
                    eprintln!("leafyui: polkit came back without the agent: {e}");
                }
            }
            continue;
        }
        if msg.kind != MessageType::MethodCall {
            continue;
        }
        // Only polkitd may ask for a password.
        let owner = conn.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner", vec![Value::str(POLKIT)]);
        let trusted = owner.ok().and_then(|m| m.arg(0).and_then(Value::as_str).map(str::to_string)).is_some_and(|o| msg.sender.as_deref() == Some(o.as_str()));
        if !trusted {
            let _ = bus.error(&msg, "org.freedesktop.DBus.Error.AccessDenied", "only polkit may call this");
        } else if msg.is_call(AGENT_IFACE, "BeginAuthentication") {
            next += 1;
            match parse(&msg, next) {
                Some(r) => {
                    let _ = requests.send(r);
                }
                None => {
                    let _ = bus.error(&msg, "org.freedesktop.PolicyKit1.Error.Failed", "nobody here can authenticate");
                }
            }
        } else if msg.is_call(AGENT_IFACE, "CancelAuthentication") {
            if let (Some(cookie), Ok(mut gone)) = (msg.arg(0).and_then(Value::as_str), gone.lock()) {
                gone.insert(cookie.to_string());
            }
            let _ = bus.reply(&msg, vec![]);
        } else {
            let _ = bus.error(&msg, "org.freedesktop.DBus.Error.UnknownMethod", "no such method");
        }
    }
}

/// `BeginAuthentication(s action, s message, s icon, a{ss} details, s cookie,
/// a(sa{sv}) identities)`.
fn parse(call: &Message, id: u32) -> Option<Request> {
    let text = |i: usize| call.arg(i).and_then(Value::as_str).map(str::to_string);
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let me = leafy_shell::lock::current_username();
    let users: Vec<String> = call
        .arg(5)?
        .as_array()?
        .iter()
        .filter_map(|i| i.as_struct())
        .filter(|i| i.first().and_then(Value::as_str) == Some("unix-user"))
        .filter_map(|i| user_name(&passwd, i.get(1)?.dict_get("uid")?.as_i64()?))
        .collect();
    // One's own password when that is enough, else the first asked for (root).
    let user = users.iter().find(|u| **u == me).or(users.first())?.clone();
    Some(Request { id, message: text(1)?, cookie: text(4)?, user, call: call.clone() })
}

fn user_name(passwd: &str, uid: i64) -> Option<String> {
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        let name = f.next()?;
        (f.nth(1)?.parse::<i64>().ok()? == uid && !name.is_empty()).then(|| name.to_string())
    })
}

#[derive(Debug, PartialEq)]
enum End {
    Granted,
    Refused,
    /// By the user, or withdrawn by polkit.
    Cancelled,
}

fn work(bus: Bus, requests: mpsc::Receiver<Request>, answers: mpsc::Receiver<Answer>, gone: Arc<Mutex<HashSet<String>>>, say: impl Fn(Event)) {
    while let Ok(r) = requests.recv() {
        let withdrawn = || gone.lock().is_ok_and(|g| g.contains(&r.cookie));
        let mut end = End::Cancelled;
        if !withdrawn() {
            say(Event::Begin { id: r.id, message: r.message.clone(), user: r.user.clone() });
            for left in (0..TRIES).rev() {
                end = match helper(&r.user) {
                    Ok((stream, greet)) => converse(stream, greet, &r, &answers, &withdrawn, &say).unwrap_or_else(|e| {
                        eprintln!("leafyui: polkit helper: {e}");
                        End::Refused
                    }),
                    Err(e) => {
                        eprintln!("leafyui: no polkit helper: {e}");
                        End::Refused
                    }
                };
                if end != End::Refused || left == 0 {
                    break;
                }
                say(Event::Failed { id: r.id });
            }
            say(Event::End { id: r.id });
        }
        let _ = match end {
            End::Granted => bus.reply(&r.call, vec![]),
            End::Cancelled => bus.error(&r.call, "org.freedesktop.PolicyKit1.Error.Cancelled", "the user gave up"),
            End::Refused => bus.error(&r.call, "org.freedesktop.PolicyKit1.Error.Failed", "authentication failed"),
        };
        if let Ok(mut g) = gone.lock() {
            g.remove(&r.cookie);
        }
    }
}

/// polkit's helper, which runs PAM as root: behind systemd's socket (polkit
/// 127 and newer; it wants the user's name first) or as a setuid program.
fn helper(user: &str) -> io::Result<(UnixStream, String)> {
    if let Ok(s) = UnixStream::connect("/run/polkit/agent-helper.socket") {
        return Ok((s, format!("{user}\n")));
    }
    let paths = ["/usr/lib/polkit-1/polkit-agent-helper-1", "/usr/libexec/polkit-agent-helper-1", "/usr/lib/policykit-1/polkit-agent-helper-1"];
    let path = paths.iter().find(|p| std::path::Path::new(p).exists()).ok_or(io::ErrorKind::NotFound)?;
    let (ours, theirs) = UnixStream::pair()?;
    let out: std::os::fd::OwnedFd = theirs.try_clone()?.into();
    let input: std::os::fd::OwnedFd = theirs.into();
    let mut child = std::process::Command::new(path).arg(user).stdin(input).stdout(out).stderr(std::process::Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok((ours, String::new()))
}

/// One try: the helper's lines become prompts, the answers go back.
fn converse(mut s: UnixStream, greet: String, r: &Request, answers: &mpsc::Receiver<Answer>, withdrawn: &dyn Fn() -> bool, say: &dyn Fn(Event)) -> io::Result<End> {
    s.write_all(format!("{greet}{}\n", r.cookie).as_bytes())?;
    // Short waits, so that giving up is noticed while PAM is thinking.
    s.set_read_timeout(Some(Duration::from_millis(150)))?;
    let mut buf = Vec::new();
    loop {
        while let Ok(a) = answers.try_recv() {
            match a {
                Answer::Cancel(id) if id == r.id => return Ok(End::Cancelled),
                Answer::Text(id, mut text) if id == r.id => {
                    text.push('\n');
                    let sent = s.write_all(text.as_bytes());
                    leafy_shell::lock::wipe(&mut text);
                    sent?;
                }
                // Meant for a request that is over.
                Answer::Text(_, mut text) => leafy_shell::lock::wipe(&mut text),
                Answer::Cancel(_) => {}
            }
        }
        if withdrawn() {
            return Ok(End::Cancelled);
        }
        let mut chunk = [0u8; 512];
        match s.read(&mut chunk) {
            Ok(0) => return Ok(End::Refused),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => continue,
            Err(e) => return Err(e),
        }
        while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
            let line = unescape(&buf[..nl]);
            buf.drain(..=nl);
            let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
            let text = rest.to_string();
            match word {
                "PAM_PROMPT_ECHO_OFF" => say(Event::Prompt { id: r.id, text, echo: false }),
                "PAM_PROMPT_ECHO_ON" => say(Event::Prompt { id: r.id, text, echo: true }),
                "PAM_ERROR_MSG" => say(Event::Note { id: r.id, text, error: true }),
                "PAM_TEXT_INFO" => say(Event::Note { id: r.id, text, error: false }),
                "SUCCESS" => return Ok(End::Granted),
                "FAILURE" => return Ok(End::Refused),
                _ => {}
            }
        }
    }
}

/// Undo GLib's `g_strescape` (letters after a backslash, octal bytes).
fn unescape(line: &[u8]) -> String {
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        if line[i] != b'\\' || i + 1 == line.len() {
            out.push(line[i]);
            i += 1;
            continue;
        }
        let digits = line[i + 1..].iter().take(3).take_while(|c| (b'0'..=b'7').contains(c)).count();
        if digits > 0 {
            out.push(line[i + 1..i + 1 + digits].iter().fold(0u32, |v, c| v * 8 + (c - b'0') as u32) as u8);
            i += 1 + digits;
        } else {
            out.push(match line[i + 1] {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                c => c,
            });
            i += 2;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request { call: Message::method_call("a.b", "/", "a.b", "C", vec![]), id: 4, message: String::new(), cookie: "1-abc".into(), user: "someone".into() }
    }

    /// Plays polkit's helper on the other end of a socket.
    fn talk(answer: Answer, verdict: &'static str) -> (End, Vec<Event>, String) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let helper = std::thread::spawn(move || {
            let mut got = String::new();
            let mut b = [0u8; 256];
            theirs.write_all(b"PAM_TEXT_INFO Zr\\303\\263b to\nPAM_PROMPT_ECHO_OFF Password: \n").unwrap();
            while got.lines().count() < 3 {
                match theirs.read(&mut b) {
                    Ok(n) if n > 0 => got.push_str(std::str::from_utf8(&b[..n]).unwrap()),
                    _ => return got,
                }
            }
            theirs.write_all(verdict.as_bytes()).unwrap();
            got
        });
        let (tx, rx) = mpsc::channel();
        let answer = std::cell::RefCell::new(Some(answer));
        let events = std::cell::RefCell::new(Vec::new());
        let end = converse(ours, "someone\n".into(), &request(), &rx, &|| false, &|e| {
            if matches!(e, Event::Prompt { .. }) {
                tx.send(answer.borrow_mut().take().unwrap()).unwrap();
            }
            events.borrow_mut().push(e);
        });
        (end.unwrap(), events.into_inner(), helper.join().unwrap())
    }

    #[test]
    fn a_conversation_with_the_helper() {
        let (end, events, got) = talk(Answer::Text(4, "pw".into()), "SUCCESS\n");
        assert_eq!(end, End::Granted);
        assert_eq!(got, "someone\n1-abc\npw\n");
        assert_eq!(events[0], Event::Note { id: 4, text: "Zrób to".into(), error: false });
        assert_eq!(events[1], Event::Prompt { id: 4, text: "Password: ".into(), echo: false });
        assert_eq!(talk(Answer::Text(4, "no".into()), "FAILURE\n").0, End::Refused);
        assert_eq!(talk(Answer::Cancel(4), "").0, End::Cancelled);
    }

    #[test]
    fn begin_authentication_is_read() {
        let user = |uid: u32| Value::Struct(vec![Value::str("unix-user"), Value::dict_sv(vec![("uid", Value::U32(uid))])]);
        let mut call = Message::method_call(
            ":1.1",
            PATH,
            AGENT_IFACE,
            "BeginAuthentication",
            vec![
                Value::str("org.freedesktop.timedate1.set-timezone"),
                Value::str("Authentication is required"),
                Value::str(""),
                Value::Array("{ss}".into(), vec![]),
                Value::str("3-xyz"),
                Value::Array("(sa{sv})".into(), vec![user(0)]),
            ],
        );
        let r = parse(&call, 9).unwrap();
        assert_eq!((r.id, r.cookie.as_str(), r.user.as_str()), (9, "3-xyz", "root"));
        call.body[5] = Value::Array("(sa{sv})".into(), vec![]);
        assert!(parse(&call, 9).is_none());
        assert_eq!(user_name("a:x:5:5::/:\nb:x:1000:5::/:", 1000).as_deref(), Some("b"));
    }
}
