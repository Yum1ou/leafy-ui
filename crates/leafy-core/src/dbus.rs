//! A small synchronous D-Bus client: enough to own a name, answer method
//! calls, emit signals and call other services (notifications, MPRIS,
//! logind, polkit).
//!
//! Pure std, no async runtime and no dependencies: one blocking reader per
//! connection (normally on its own thread) and a cloneable [`Sender`] that
//! other threads use to emit signals or replies. Unix file descriptors are
//! received (logind inhibitors hand one back) but never sent.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A D-Bus value. Arrays carry their element signature so an empty array
/// still serialises with the right type.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Sig(String),
    Array(String, Vec<Value>),
    Struct(Vec<Value>),
    DictEntry(Box<Value>, Box<Value>),
    Variant(Box<Value>),
    UnixFd(u32),
}

impl Value {
    pub fn signature(&self) -> String {
        match self {
            Value::Byte(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::I16(_) => "n".into(),
            Value::U16(_) => "q".into(),
            Value::I32(_) => "i".into(),
            Value::U32(_) => "u".into(),
            Value::I64(_) => "x".into(),
            Value::U64(_) => "t".into(),
            Value::F64(_) => "d".into(),
            Value::Str(_) => "s".into(),
            Value::Path(_) => "o".into(),
            Value::Sig(_) => "g".into(),
            Value::Array(elem, _) => format!("a{elem}"),
            Value::Struct(fields) => {
                let mut s = String::from("(");
                for f in fields {
                    s.push_str(&f.signature());
                }
                s.push(')');
                s
            }
            Value::DictEntry(k, v) => format!("{{{}{}}}", k.signature(), v.signature()),
            Value::Variant(_) => "v".into(),
            Value::UnixFd(_) => "h".into(),
        }
    }

    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    pub fn variant(v: Value) -> Value {
        Value::Variant(Box::new(v))
    }

    /// `as` from strings.
    pub fn str_array<S: AsRef<str>>(items: &[S]) -> Value {
        Value::Array("s".into(), items.iter().map(|s| Value::Str(s.as_ref().to_string())).collect())
    }

    /// `a{sv}` from pairs.
    pub fn dict_sv(pairs: Vec<(&str, Value)>) -> Value {
        Value::Array(
            "{sv}".into(),
            pairs
                .into_iter()
                .map(|(k, v)| Value::DictEntry(Box::new(Value::str(k)), Box::new(Value::variant(v))))
                .collect(),
        )
    }

    /// The value inside any number of variants.
    pub fn inner(&self) -> &Value {
        match self {
            Value::Variant(v) => v.inner(),
            other => other,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.inner() {
            Value::Str(s) | Value::Path(s) | Value::Sig(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.inner() {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Any integer type, widened.
    pub fn as_i64(&self) -> Option<i64> {
        Some(match self.inner() {
            Value::Byte(v) => *v as i64,
            Value::I16(v) => *v as i64,
            Value::U16(v) => *v as i64,
            Value::I32(v) => *v as i64,
            Value::U32(v) => *v as i64,
            Value::I64(v) => *v,
            Value::U64(v) => *v as i64,
            _ => return None,
        })
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self.inner() {
            Value::F64(v) => Some(*v),
            other => other.as_i64().map(|v| v as f64),
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self.inner() {
            Value::Array(_, items) => Some(items),
            _ => None,
        }
    }

    pub fn as_struct(&self) -> Option<&[Value]> {
        match self.inner() {
            Value::Struct(items) => Some(items),
            _ => None,
        }
    }

    /// Look `key` up in an `a{s…}` dictionary.
    pub fn dict_get(&self, key: &str) -> Option<&Value> {
        self.as_array()?.iter().find_map(|entry| match entry {
            Value::DictEntry(k, v) if k.as_str() == Some(key) => Some(v.inner()),
            _ => None,
        })
    }

    /// Strings of an `as`.
    pub fn as_strings(&self) -> Vec<String> {
        self.as_array()
            .map(|items| items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageType {
    MethodCall = 1,
    MethodReturn = 2,
    Error = 3,
    Signal = 4,
}

/// The caller does not wait for a reply.
pub const FLAG_NO_REPLY: u8 = 0x1;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub kind: MessageType,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    /// File descriptors that came with the message (`UNIX_FDS` field);
    /// [`Connection::call_with_fds`] hands them over.
    pub unix_fds: u32,
    pub body: Vec<Value>,
}

impl Message {
    fn new(kind: MessageType) -> Self {
        Message {
            kind,
            flags: 0,
            serial: 0,
            path: None,
            interface: None,
            member: None,
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: None,
            unix_fds: 0,
            body: Vec::new(),
        }
    }

    pub fn method_call(destination: &str, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Self {
        let mut m = Message::new(MessageType::MethodCall);
        m.destination = Some(destination.into());
        m.path = Some(path.into());
        m.interface = Some(interface.into());
        m.member = Some(member.into());
        m.body = body;
        m
    }

    pub fn signal(path: &str, interface: &str, member: &str, body: Vec<Value>) -> Self {
        let mut m = Message::new(MessageType::Signal);
        m.path = Some(path.into());
        m.interface = Some(interface.into());
        m.member = Some(member.into());
        m.body = body;
        m
    }

    /// The reply to `call` (no reply is sent when the caller asked for none).
    pub fn reply_to(call: &Message, body: Vec<Value>) -> Self {
        let mut m = Message::new(MessageType::MethodReturn);
        m.reply_serial = Some(call.serial);
        m.destination = call.sender.clone();
        m.body = body;
        m
    }

    pub fn error_to(call: &Message, name: &str, text: &str) -> Self {
        let mut m = Message::new(MessageType::Error);
        m.reply_serial = Some(call.serial);
        m.destination = call.sender.clone();
        m.error_name = Some(name.into());
        m.body = vec![Value::str(text)];
        m
    }

    pub fn is_call(&self, interface: &str, member: &str) -> bool {
        self.kind == MessageType::MethodCall
            && self.member.as_deref() == Some(member)
            && self.interface.as_deref().is_none_or(|i| i == interface)
    }

    pub fn is_signal(&self, interface: &str, member: &str) -> bool {
        self.kind == MessageType::Signal
            && self.member.as_deref() == Some(member)
            && self.interface.as_deref() == Some(interface)
    }

    pub fn signature(&self) -> String {
        self.body.iter().map(Value::signature).collect()
    }

    pub fn arg(&self, index: usize) -> Option<&Value> {
        self.body.get(index)
    }

    /// Serialise with `serial` (little endian).
    pub fn encode(&self, serial: u32) -> Vec<u8> {
        let mut body = Writer::default();
        for v in &self.body {
            body.value(v);
        }
        let mut fields = Vec::new();
        let field = |code: u8, v: Value| Value::Struct(vec![Value::Byte(code), Value::variant(v)]);
        if let Some(p) = &self.path {
            fields.push(field(1, Value::Path(p.clone())));
        }
        if let Some(i) = &self.interface {
            fields.push(field(2, Value::str(i.clone())));
        }
        if let Some(m) = &self.member {
            fields.push(field(3, Value::str(m.clone())));
        }
        if let Some(e) = &self.error_name {
            fields.push(field(4, Value::str(e.clone())));
        }
        if let Some(r) = self.reply_serial {
            fields.push(field(5, Value::U32(r)));
        }
        if let Some(d) = &self.destination {
            fields.push(field(6, Value::str(d.clone())));
        }
        if let Some(s) = &self.sender {
            fields.push(field(7, Value::str(s.clone())));
        }
        let sig = self.signature();
        if !sig.is_empty() {
            fields.push(field(8, Value::Sig(sig)));
        }
        let mut w = Writer::default();
        w.buf.extend_from_slice(&[b'l', self.kind as u8, self.flags, 1]);
        w.u32(body.buf.len() as u32);
        w.u32(serial);
        w.value(&Value::Array("(yv)".into(), fields));
        w.align(8);
        w.buf.extend_from_slice(&body.buf);
        w.buf
    }

    /// Parse one complete message.
    pub fn decode(buf: &[u8]) -> io::Result<Message> {
        if buf.len() < 16 {
            return Err(bad("short message"));
        }
        let be = match buf[0] {
            b'l' => false,
            b'B' => true,
            _ => return Err(bad("bad endianness")),
        };
        let kind = match buf[1] {
            1 => MessageType::MethodCall,
            2 => MessageType::MethodReturn,
            3 => MessageType::Error,
            4 => MessageType::Signal,
            _ => return Err(bad("bad message type")),
        };
        let mut r = Reader { buf, pos: 4, be };
        let body_len = r.u32()? as usize;
        let serial = r.u32()?;
        let fields = r.value("a(yv)")?;
        r.align(8)?;
        let mut m = Message::new(kind);
        m.flags = buf[2];
        m.serial = serial;
        let mut sig = String::new();
        for f in fields.as_array().unwrap_or(&[]) {
            let Some([code, v]) = f.as_struct() else { continue };
            let Value::Byte(code) = code else { continue };
            let v = v.inner();
            match code {
                1 => m.path = v.as_str().map(str::to_string),
                2 => m.interface = v.as_str().map(str::to_string),
                3 => m.member = v.as_str().map(str::to_string),
                4 => m.error_name = v.as_str().map(str::to_string),
                5 => m.reply_serial = v.as_i64().map(|s| s as u32),
                6 => m.destination = v.as_str().map(str::to_string),
                7 => m.sender = v.as_str().map(str::to_string),
                8 => sig = v.as_str().unwrap_or("").to_string(),
                9 => m.unix_fds = v.as_i64().unwrap_or(0) as u32,
                _ => {}
            }
        }
        let end = r.pos.checked_add(body_len).filter(|&e| e <= buf.len()).ok_or_else(|| bad("truncated body"))?;
        let mut rest = sig.as_str();
        while !rest.is_empty() {
            let (one, tail) = split_type(rest)?;
            m.body.push(r.value(one)?);
            rest = tail;
        }
        if r.pos > end {
            return Err(bad("body overrun"));
        }
        Ok(m)
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("dbus: {what}"))
}

/// First complete type of a signature and the rest.
fn split_type(sig: &str) -> io::Result<(&str, &str)> {
    let bytes = sig.as_bytes();
    let mut i = 0;
    // Prefix `a`s belong to the element that follows.
    while i < bytes.len() && bytes[i] == b'a' {
        i += 1;
    }
    let c = *bytes.get(i).ok_or_else(|| bad("signature ends in an array"))?;
    let end = match c {
        b'(' | b'{' => {
            let (open, close) = if c == b'(' { (b'(', b')') } else { (b'{', b'}') };
            let mut depth = 0usize;
            let mut j = i;
            loop {
                let ch = *bytes.get(j).ok_or_else(|| bad("unbalanced signature"))?;
                if ch == open {
                    depth += 1;
                } else if ch == close {
                    depth -= 1;
                    if depth == 0 {
                        break j + 1;
                    }
                }
                j += 1;
            }
        }
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'v' | b'h' => i + 1,
        _ => return Err(bad("unknown type code")),
    };
    Ok((&sig[..end], &sig[end..]))
}

fn alignment(sig: &str) -> usize {
    match sig.as_bytes().first() {
        Some(b'n' | b'q') => 2,
        Some(b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h') => 4,
        Some(b'x' | b't' | b'd' | b'(' | b'{') => 8,
        _ => 1,
    }
}

#[derive(Default)]
struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn align(&mut self, n: usize) {
        while self.buf.len() % n != 0 {
            self.buf.push(0);
        }
    }

    fn u32(&mut self, v: u32) {
        self.align(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn string(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }

    fn sig(&mut self, s: &str) {
        self.buf.push(s.len() as u8);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }

    fn value(&mut self, v: &Value) {
        match v {
            Value::Byte(b) => self.buf.push(*b),
            Value::Bool(b) => self.u32(*b as u32),
            Value::I16(n) => {
                self.align(2);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U16(n) => {
                self.align(2);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::I32(n) => {
                self.align(4);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U32(n) | Value::UnixFd(n) => self.u32(*n),
            Value::I64(n) => {
                self.align(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::U64(n) => {
                self.align(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::F64(n) => {
                self.align(8);
                self.buf.extend_from_slice(&n.to_le_bytes());
            }
            Value::Str(s) | Value::Path(s) => self.string(s),
            Value::Sig(s) => self.sig(s),
            Value::Array(elem, items) => {
                self.align(4);
                let len_at = self.buf.len();
                self.buf.extend_from_slice(&[0; 4]);
                self.align(alignment(elem));
                let start = self.buf.len();
                for item in items {
                    self.value(item);
                }
                let len = (self.buf.len() - start) as u32;
                self.buf[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
            }
            Value::Struct(fields) => {
                self.align(8);
                for f in fields {
                    self.value(f);
                }
            }
            Value::DictEntry(k, v) => {
                self.align(8);
                self.value(k);
                self.value(v);
            }
            Value::Variant(inner) => {
                self.sig(&inner.signature());
                self.value(inner);
            }
        }
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    be: bool,
}

impl Reader<'_> {
    fn align(&mut self, n: usize) -> io::Result<()> {
        let to = self.pos.div_ceil(n) * n;
        if to > self.buf.len() {
            return Err(bad("padding past the end"));
        }
        self.pos = to;
        Ok(())
    }

    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or_else(|| bad("value past the end"))?;
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn fixed<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.align(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        if self.be {
            a.reverse();
        }
        Ok(a)
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.fixed::<4>()?))
    }

    fn string(&mut self) -> io::Result<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?.to_vec();
        self.take(1)?;
        String::from_utf8(bytes).map_err(|_| bad("string is not UTF-8"))
    }

    fn sig(&mut self) -> io::Result<String> {
        let len = self.take(1)?[0] as usize;
        let bytes = self.take(len)?.to_vec();
        self.take(1)?;
        String::from_utf8(bytes).map_err(|_| bad("signature is not UTF-8"))
    }

    fn value(&mut self, sig: &str) -> io::Result<Value> {
        let code = *sig.as_bytes().first().ok_or_else(|| bad("empty signature"))?;
        Ok(match code {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => Value::Bool(self.u32()? != 0),
            b'n' => Value::I16(i16::from_le_bytes(self.fixed::<2>()?)),
            b'q' => Value::U16(u16::from_le_bytes(self.fixed::<2>()?)),
            b'i' => Value::I32(i32::from_le_bytes(self.fixed::<4>()?)),
            b'u' => Value::U32(self.u32()?),
            b'h' => Value::UnixFd(self.u32()?),
            b'x' => Value::I64(i64::from_le_bytes(self.fixed::<8>()?)),
            b't' => Value::U64(u64::from_le_bytes(self.fixed::<8>()?)),
            b'd' => Value::F64(f64::from_le_bytes(self.fixed::<8>()?)),
            b's' => Value::Str(self.string()?),
            b'o' => Value::Path(self.string()?),
            b'g' => Value::Sig(self.sig()?),
            b'v' => {
                let inner_sig = self.sig()?;
                let (one, rest) = split_type(&inner_sig)?;
                if !rest.is_empty() {
                    return Err(bad("variant holds more than one type"));
                }
                Value::variant(self.value(one)?)
            }
            b'a' => {
                let elem = &sig[1..];
                let (elem, _) = split_type(elem)?;
                let len = self.u32()? as usize;
                self.align(alignment(elem))?;
                let end = self.pos.checked_add(len).filter(|&e| e <= self.buf.len()).ok_or_else(|| bad("array past the end"))?;
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(self.value(elem)?);
                }
                Value::Array(elem.to_string(), items)
            }
            b'(' => {
                self.align(8)?;
                let mut inner = &sig[1..sig.len() - 1];
                let mut fields = Vec::new();
                while !inner.is_empty() {
                    let (one, rest) = split_type(inner)?;
                    fields.push(self.value(one)?);
                    inner = rest;
                }
                Value::Struct(fields)
            }
            b'{' => {
                self.align(8)?;
                let inner = &sig[1..sig.len() - 1];
                let (k, rest) = split_type(inner)?;
                let (v, _) = split_type(rest)?;
                let key = self.value(k)?;
                let val = self.value(v)?;
                Value::DictEntry(Box::new(key), Box::new(val))
            }
            _ => return Err(bad("unknown type code")),
        })
    }
}

/// Writes messages; cheap to clone and usable from any thread.
#[derive(Clone)]
pub struct Sender {
    stream: Arc<Mutex<UnixStream>>,
    serial: Arc<AtomicU32>,
}

impl Sender {
    /// Send `msg`; returns the serial it went out with.
    pub fn send(&self, msg: &Message) -> io::Result<u32> {
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let bytes = msg.encode(serial);
        let mut stream = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        stream.write_all(&bytes)?;
        Ok(serial)
    }

    pub fn reply(&self, call: &Message, body: Vec<Value>) -> io::Result<()> {
        if call.flags & FLAG_NO_REPLY == 0 {
            self.send(&Message::reply_to(call, body))?;
        }
        Ok(())
    }

    pub fn error(&self, call: &Message, name: &str, text: &str) -> io::Result<()> {
        if call.flags & FLAG_NO_REPLY == 0 {
            self.send(&Message::error_to(call, name, text))?;
        }
        Ok(())
    }

    pub fn emit(&self, path: &str, interface: &str, member: &str, body: Vec<Value>) -> io::Result<()> {
        self.send(&Message::signal(path, interface, member, body)).map(|_| ())
    }
}

/// One bus connection. Reading happens here; [`Connection::sender`] hands
/// out writers.
pub struct Connection {
    reader: UnixStream,
    sender: Sender,
    pending: Vec<u8>,
    /// Descriptors received but not yet matched to their message.
    fds: VecDeque<OwnedFd>,
    queue: VecDeque<Message>,
    unique_name: String,
}

/// `RequestName` flag: fail instead of waiting in line for the name.
pub const NAME_DO_NOT_QUEUE: u32 = 0x4;
/// `RequestName` result: we own the name.
pub const NAME_PRIMARY_OWNER: u32 = 1;

impl Connection {
    /// The user's session bus (`DBUS_SESSION_BUS_ADDRESS`, else
    /// `$XDG_RUNTIME_DIR/bus`, which a session started from a TTY still has).
    pub fn session() -> io::Result<Self> {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().filter(|a| !a.is_empty()).unwrap_or_else(|| {
            let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", current_uid()));
            format!("unix:path={dir}/bus")
        });
        Self::open(&address)
    }

    pub fn system() -> io::Result<Self> {
        let address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
            .ok()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "unix:path=/run/dbus/system_bus_socket".into());
        Self::open(&address)
    }

    /// Connect to the first usable `unix:` address of a `;`-separated list.
    pub fn open(addresses: &str) -> io::Result<Self> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "dbus: no usable address");
        for address in addresses.split(';') {
            match connect_unix(address) {
                Ok(stream) => return Self::handshake(stream),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn handshake(mut stream: UnixStream) -> io::Result<Self> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let uid_hex: String = current_uid().to_string().bytes().map(|b| format!("{b:02x}")).collect();
        stream.write_all(format!("\0AUTH EXTERNAL {uid_hex}\r\n").as_bytes())?;
        let line = read_line(&mut stream)?;
        if !line.starts_with("OK ") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("dbus: auth refused: {line}")));
        }
        // Ask for descriptor passing; a bus that refuses still works, it
        // just cannot hand back inhibitor fds.
        stream.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
        let _agreed = read_line(&mut stream)?.starts_with("AGREE_UNIX_FD");
        stream.write_all(b"BEGIN\r\n")?;
        let writer = stream.try_clone()?;
        let mut conn = Connection {
            reader: stream,
            sender: Sender { stream: Arc::new(Mutex::new(writer)), serial: Arc::new(AtomicU32::new(1)) },
            pending: Vec::new(),
            fds: VecDeque::new(),
            queue: VecDeque::new(),
            unique_name: String::new(),
        };
        let reply = conn.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", vec![])?;
        conn.unique_name = reply.arg(0).and_then(Value::as_str).unwrap_or("").to_string();
        conn.reader.set_read_timeout(None)?;
        Ok(conn)
    }

    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }

    /// Call a method and wait (up to 25 s, the libdbus default) for its
    /// reply. Messages that arrive meanwhile are kept for [`Self::recv`].
    pub fn call(&mut self, dest: &str, path: &str, iface: &str, member: &str, body: Vec<Value>) -> io::Result<Message> {
        self.call_timeout(dest, path, iface, member, body, Duration::from_secs(25))
    }

    pub fn call_timeout(
        &mut self,
        dest: &str,
        path: &str,
        iface: &str,
        member: &str,
        body: Vec<Value>,
        timeout: Duration,
    ) -> io::Result<Message> {
        self.call_with_fds(dest, path, iface, member, body, timeout).map(|(m, _)| m)
    }

    /// Like [`Self::call_timeout`], also returning the descriptors the reply
    /// carried (e.g. logind `Inhibit`: dropping the fd releases the lock).
    pub fn call_with_fds(
        &mut self,
        dest: &str,
        path: &str,
        iface: &str,
        member: &str,
        body: Vec<Value>,
        timeout: Duration,
    ) -> io::Result<(Message, Vec<OwnedFd>)> {
        let serial = self.sender.send(&Message::method_call(dest, path, iface, member, body))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("dbus: {member} timed out")));
            }
            let msg = self.read_message(Some(left))?;
            let Some(msg) = msg else { continue };
            let fds = self.take_fds(msg.unix_fds);
            if msg.reply_serial == Some(serial) && matches!(msg.kind, MessageType::MethodReturn | MessageType::Error) {
                if msg.kind == MessageType::Error {
                    let text = msg.arg(0).and_then(Value::as_str).unwrap_or("");
                    return Err(io::Error::other(format!("{}: {text}", msg.error_name.as_deref().unwrap_or("dbus error"))));
                }
                return Ok((msg, fds));
            }
            // Nobody else asks for descriptors: they close here.
            drop(fds);
            self.queue.push_back(msg);
        }
    }

    /// Next incoming message, blocking.
    pub fn recv(&mut self) -> io::Result<Message> {
        loop {
            if let Some(m) = self.queue.pop_front() {
                return Ok(m);
            }
            if let Some(m) = self.read_message(None)? {
                drop(self.take_fds(m.unix_fds));
                return Ok(m);
            }
        }
    }

    fn take_fds(&mut self, n: u32) -> Vec<OwnedFd> {
        let n = (n as usize).min(self.fds.len());
        self.fds.drain(..n).collect()
    }

    /// Next incoming message, or `None` after `timeout`.
    pub fn recv_timeout(&mut self, timeout: Duration) -> io::Result<Option<Message>> {
        if let Some(m) = self.queue.pop_front() {
            return Ok(Some(m));
        }
        let m = self.read_message(Some(timeout))?;
        if let Some(m) = &m {
            drop(self.take_fds(m.unix_fds));
        }
        Ok(m)
    }

    pub fn request_name(&mut self, name: &str, flags: u32) -> io::Result<u32> {
        let r = self.call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            vec![Value::str(name), Value::U32(flags)],
        )?;
        Ok(r.arg(0).and_then(Value::as_i64).unwrap_or(0) as u32)
    }

    /// Subscribe to signals, e.g. `type='signal',interface='org.foo'`.
    pub fn add_match(&mut self, rule: &str) -> io::Result<()> {
        self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "AddMatch", vec![Value::str(rule)])
            .map(|_| ())
    }

    /// `org.freedesktop.DBus.Properties.Get`, unwrapped.
    pub fn get_property(&mut self, dest: &str, path: &str, iface: &str, name: &str) -> io::Result<Value> {
        let r = self.call(dest, path, "org.freedesktop.DBus.Properties", "Get", vec![Value::str(iface), Value::str(name)])?;
        r.body.into_iter().next().map(|v| v.inner().clone()).ok_or_else(|| bad("empty Get reply"))
    }

    fn read_message(&mut self, timeout: Option<Duration>) -> io::Result<Option<Message>> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            if let Some(len) = message_len(&self.pending)? {
                if self.pending.len() >= len {
                    let msg = Message::decode(&self.pending[..len]);
                    self.pending.drain(..len);
                    return msg.map(Some);
                }
            }
            let wait = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    Some(left)
                }
                None => None,
            };
            self.reader.set_read_timeout(wait)?;
            let mut chunk = [0u8; 8192];
            match recv_with_fds(&self.reader, &mut chunk, &mut self.fds) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "dbus: bus closed the connection")),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// `recvmsg` with room for passed descriptors (`SCM_RIGHTS`); they are
/// opened close-on-exec and queued in arrival order, which is message order.
#[cfg(all(target_os = "linux", target_pointer_width = "64", target_endian = "little"))]
fn recv_with_fds(stream: &UnixStream, buf: &mut [u8], fds: &mut VecDeque<OwnedFd>) -> io::Result<usize> {
    use std::ffi::c_void;
    #[repr(C)]
    struct IoVec {
        base: *mut c_void,
        len: usize,
    }
    #[repr(C)]
    struct MsgHdr {
        name: *mut c_void,
        namelen: u32,
        iov: *mut IoVec,
        iovlen: usize,
        control: *mut c_void,
        controllen: usize,
        flags: i32,
    }
    #[repr(C)]
    struct CmsgHdr {
        len: usize,
        level: i32,
        kind: i32,
    }
    extern "C" {
        fn recvmsg(fd: i32, msg: *mut MsgHdr, flags: i32) -> isize;
    }
    const SOL_SOCKET: i32 = 1;
    const SCM_RIGHTS: i32 = 1;
    const MSG_CMSG_CLOEXEC: i32 = 0x4000_0000;
    let mut iov = IoVec { base: buf.as_mut_ptr().cast(), len: buf.len() };
    // Room for 32 descriptors; aligned like `cmsghdr`.
    let mut control = [0u64; 20];
    let mut msg = MsgHdr {
        name: std::ptr::null_mut(),
        namelen: 0,
        iov: &mut iov,
        iovlen: 1,
        control: control.as_mut_ptr().cast(),
        controllen: std::mem::size_of_val(&control),
        flags: 0,
    };
    // SAFETY: every pointer refers to a live local buffer of the stated size.
    let n = unsafe { recvmsg(stream.as_raw_fd(), &mut msg, MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let header = std::mem::size_of::<CmsgHdr>();
    let base = control.as_ptr().cast::<u8>();
    let mut at = 0usize;
    while at + header <= msg.controllen {
        // SAFETY: `at + header` lies inside `control` (checked above).
        let cmsg = unsafe { std::ptr::read_unaligned(base.add(at).cast::<CmsgHdr>()) };
        if cmsg.len < header || at + cmsg.len > msg.controllen {
            break;
        }
        if cmsg.level == SOL_SOCKET && cmsg.kind == SCM_RIGHTS {
            let count = (cmsg.len - header) / 4;
            for i in 0..count {
                // SAFETY: inside the cmsg's data, which the kernel filled.
                let fd = unsafe { std::ptr::read_unaligned(base.add(at + header + i * 4).cast::<i32>()) };
                if fd >= 0 {
                    // SAFETY: the kernel just gave us this descriptor.
                    fds.push_back(unsafe { OwnedFd::from_raw_fd(fd) });
                }
            }
        }
        at += cmsg.len.div_ceil(8) * 8;
    }
    Ok(n as usize)
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64", target_endian = "little")))]
fn recv_with_fds(stream: &UnixStream, buf: &mut [u8], _fds: &mut VecDeque<OwnedFd>) -> io::Result<usize> {
    (&*stream).read(buf)
}

/// Total length of the message at the start of `buf`, once its fixed header
/// is in.
fn message_len(buf: &[u8]) -> io::Result<Option<usize>> {
    if buf.len() < 16 {
        return Ok(None);
    }
    let be = match buf[0] {
        b'l' => false,
        b'B' => true,
        _ => return Err(bad("bad endianness")),
    };
    let word = |at: usize| {
        let b = [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]];
        if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let body = word(4) as usize;
    let fields = word(12) as usize;
    let header = (16 + fields).div_ceil(8) * 8;
    let total = header + body;
    // The spec caps messages at 128 MiB.
    if total > 128 << 20 {
        return Err(bad("message too large"));
    }
    Ok(Some(total))
}

fn read_line(stream: &mut UnixStream) -> io::Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\r\n") {
        match stream.read(&mut byte) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "dbus: closed during auth")),
            Ok(_) => {}
            // A signal landed mid-read (seen in the tests): read again.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        line.push(byte[0]);
        if line.len() > 512 {
            return Err(bad("auth line too long"));
        }
    }
    line.truncate(line.len() - 2);
    Ok(String::from_utf8_lossy(&line).into_owned())
}

fn connect_unix(address: &str) -> io::Result<UnixStream> {
    let rest = address.trim().strip_prefix("unix:").ok_or_else(|| bad("only unix: addresses are supported"))?;
    for kv in rest.split(',') {
        if let Some(path) = kv.strip_prefix("path=") {
            return UnixStream::connect(unescape(path));
        }
        if let Some(name) = kv.strip_prefix("abstract=") {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(unescape(name).as_bytes())?;
            return UnixStream::connect_addr(&addr);
        }
    }
    Err(bad("unix address without path"))
}

/// `%xx` escapes of D-Bus addresses.
fn unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn current_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a running logind; `cargo test -- --ignored` on a real session.
    #[test]
    #[ignore]
    fn logind_inhibit_hands_back_a_descriptor() {
        let mut bus = Connection::system().expect("system bus");
        let (reply, fds) = bus
            .call_with_fds(
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "Inhibit",
                vec![Value::str("idle"), Value::str("LeafyUI test"), Value::str("test"), Value::str("block")],
                Duration::from_secs(5),
            )
            .expect("Inhibit");
        assert_eq!(reply.unix_fds, 1);
        assert_eq!(fds.len(), 1);
        assert!(fds[0].as_raw_fd() >= 0);
    }

    #[test]
    fn messages_survive_a_round_trip() {
        let mut m = Message::method_call(
            "org.example",
            "/org/example",
            "org.example.Iface",
            "Notify",
            vec![
                Value::str("app"),
                Value::U32(7),
                Value::str_array(&["default", "Open"]),
                Value::dict_sv(vec![("urgency", Value::Byte(2)), ("image-path", Value::str("/x.png"))]),
                Value::I32(-1),
                Value::Struct(vec![Value::I64(-5), Value::F64(0.5), Value::Bool(true)]),
                Value::Array("s".into(), vec![]),
            ],
        );
        m.flags = FLAG_NO_REPLY;
        let bytes = m.encode(42);
        assert_eq!(message_len(&bytes).unwrap(), Some(bytes.len()));
        let back = Message::decode(&bytes).unwrap();
        assert_eq!(back.serial, 42);
        assert_eq!(back.signature(), "suasa{sv}i(xdb)as");
        m.serial = 42;
        assert_eq!(back, m);
        let hints = back.arg(3).unwrap();
        assert_eq!(hints.dict_get("urgency").and_then(Value::as_i64), Some(2));
        assert_eq!(hints.dict_get("image-path").and_then(Value::as_str), Some("/x.png"));
    }

    #[test]
    fn signatures_split_into_complete_types() {
        assert_eq!(split_type("a{sv}i").unwrap(), ("a{sv}", "i"));
        assert_eq!(split_type("(ia(ss))s").unwrap(), ("(ia(ss))", "s"));
        assert_eq!(split_type("aas").unwrap(), ("aas", ""));
        assert!(split_type("a").is_err());
        assert!(split_type("(ii").is_err());
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let mut bytes = Message::signal("/a", "a.b", "C", vec![Value::str("hello")]).encode(1);
        for cut in 0..bytes.len() {
            let _ = Message::decode(&bytes[..cut]);
        }
        let n = bytes.len();
        bytes[n - 8] = 0xff; // string length far past the end
        assert!(Message::decode(&bytes).is_err());
    }

    #[test]
    fn talks_to_the_session_bus() {
        // Skipped where there is no bus (build machines, containers).
        let Ok(mut conn) = Connection::session() else { return };
        assert!(conn.unique_name().starts_with(':'));
        let names = conn
            .call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", vec![])
            .unwrap();
        assert!(names.arg(0).unwrap().as_strings().iter().any(|n| n == "org.freedesktop.DBus"));
        // Own a private name, call ourselves through the bus and answer.
        let name = format!("org.leafyui.Test{}", std::process::id());
        assert_eq!(conn.request_name(&name, NAME_DO_NOT_QUEUE).unwrap(), NAME_PRIMARY_OWNER);
        let mut client = Connection::session().unwrap();
        let tx = client.sender();
        let serial = tx
            .send(&Message::method_call(&name, "/t", "org.leafyui.Test", "Echo", vec![Value::str("zażółć")]))
            .unwrap();
        // The bus announces NameAcquired first; skip signals.
        let call = loop {
            let m = conn.recv_timeout(Duration::from_secs(5)).unwrap().expect("call");
            if m.kind == MessageType::MethodCall {
                break m;
            }
        };
        assert!(call.is_call("org.leafyui.Test", "Echo"));
        conn.sender().reply(&call, vec![call.arg(0).unwrap().clone()]).unwrap();
        let reply = loop {
            let m = client.recv_timeout(Duration::from_secs(5)).unwrap().expect("reply");
            if m.reply_serial == Some(serial) {
                break m;
            }
        };
        assert_eq!(reply.arg(0).and_then(Value::as_str), Some("zażółć"));
    }
}
