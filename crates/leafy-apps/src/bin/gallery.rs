//! `leafy-gallery` — open the Gallery app of a running LeafyUI session.
//!
//! Window inside the shell, not a second process owning a second
//! copy of the config, so this binary only asks the session to show it. That
//! is what a menu entry can launch, and it also means the page is always
//! current: there is no cache to invalidate.

use leafy_core::ipc::Reply;
use leafy_core::paths;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const USAGE: &str = "\
leafy-gallery — open the LeafyUI window

  leafy-gallery            open
  leafy-gallery close      close it
";

fn main() {
    let action = match std::env::args().nth(1).as_deref() {
        None | Some("open") => None,
        Some("close") => Some("close"),
        Some("-h") | Some("--help") | Some("help") => {
            print!("{USAGE}");
            return;
        }
        Some(other) => {
            eprintln!("leafy-gallery: unknown action `{other}`");
            std::process::exit(2);
        }
    };

    let socket = paths::control_socket();
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!(
                "leafy-gallery: LeafyUI is not running at {} ({err}).\n\
                 Start the session first: pick LeafyUI on the login screen, or run `leafyui` on a free TTY.",
                socket.display()
            );
            std::process::exit(2);
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    // The shell interprets a bare `files` as a toggle; an explicit action
    // makes the menu entry deterministic (always open, never close).
    let line = match action {
        Some(action) => format!("gallery {action}"),
        None => "gallery open".to_string(),
    };

    {
        let mut writer = &stream;
        if let Err(err) = writeln!(writer, "{line}") {
            eprintln!("leafy-gallery: cannot talk to the session: {err}");
            std::process::exit(2);
        }
    }
    let mut response = String::new();
    if BufReader::new(&stream).read_line(&mut response).is_err() {
        eprintln!("leafy-gallery: no reply from the session");
        std::process::exit(2);
    }
    match Reply::parse(response.trim()) {
        Some(reply) if reply.ok => {}
        Some(reply) => {
            let message = reply
                .data
                .get("error")
                .and_then(|value| value.str())
                .unwrap_or("the session rejected the request");
            eprintln!("leafy-gallery: {message}");
            std::process::exit(1);
        }
        None => {
            eprintln!("leafy-gallery: malformed reply");
            std::process::exit(1);
        }
    }
}
