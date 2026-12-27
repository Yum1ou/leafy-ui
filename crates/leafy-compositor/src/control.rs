//! Control socket server for the running compositor.
//!
//! A single non-blocking `SOCK_STREAM` listener in `$XDG_RUNTIME_DIR`, mode
//! 0600. Requests are one line, replies one JSON line. No async runtime, no
//! thread per client: the compositor drains the listener once per frame.

use leafy_core::{ipc::Reply, ipc::Request, paths};
use leafy_shell::{Action, Shell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

pub struct Control {
    listener: UnixListener,
    path: PathBuf,
}

impl Control {
    /// Bind the socket, replacing a stale one left by a crashed session.
    pub fn bind() -> std::io::Result<Self> {
        let path = paths::control_socket();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // A connectable socket means another instance is alive; refuse rather
        // than stealing it. A stale file is removed.
        if path.exists() {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "another LeafyUI instance owns the control socket",
                    ))
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        let listener = UnixListener::bind(&path)?;
        // Only this user may control the session.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        listener.set_nonblocking(true)?;
        Ok(Self { listener, path })
    }

    /// The listening socket, for the event loop to wake on new requests.
    pub fn listener_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.listener.as_fd()
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.path
    }

    /// Drain pending requests. Each one is handled by the shell; the returned
    /// actions are executed by the caller, which owns process spawning.
    pub fn poll(&self, shell: &mut Shell) -> Vec<Action> {
        let mut actions = Vec::new();
        loop {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            let _ = serve(stream, shell, &mut actions);
            // Most requests change the shell without an action (a panel
            // opens): the screen must still be drawn again now, not at the
            // next idle tick.
            if actions.is_empty() {
                actions.push(Action::Handled);
            }
        }
        actions
    }
}

fn serve(
    mut stream: UnixStream,
    shell: &mut Shell,
    actions: &mut Vec<Action>,
) -> std::io::Result<()> {
    let mut line = String::new();
    {
        let clone = stream.try_clone()?;
        let mut reader = BufReader::new(clone);
        // Cap the request size so a hostile local client cannot balloon RSS.
        let mut limited = std::io::Read::take(&mut reader, 4096);
        if limited.read_line(&mut line).is_err() {
            return Ok(());
        }
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let (reply, action) = match Request::parse(trimmed) {
        Ok(request) => {
            let result = shell.handle(&request);
            if request.mutates_config() {
                crate::session::save_config(&shell.config);
            }
            result
        }
        Err(err) => (Reply::error(err.to_string()), None),
    };
    if let Some(action) = action {
        actions.push(action);
    }
    let mut out = reply.to_json();
    out.push('\n');
    stream.write_all(out.as_bytes())?;
    let _ = stream.flush();
    Ok(())
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn socket_round_trip_through_shell() {
        // Bind on a private temp path so tests never touch a live session.
        let path = std::env::temp_dir().join(format!(
            "leafy-control-{}-{:?}.sock",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let control = Control {
            listener,
            path: path.clone(),
        };

        let mut config = leafy_core::config::Config::default();
        config.modules.clear();
        let mut shell = Shell::new(config);

        // The client has to run concurrently: the server only serves when the
        // compositor polls, so reading on the same thread would deadlock.
        let socket = path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut client = UnixStream::connect(&socket).unwrap();
            client.write_all(b"version\n").unwrap();
            let mut reader = BufReader::new(client);
            let mut response = String::new();
            reader.read_line(&mut response).unwrap();
            let _ = tx.send(response);
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut response = None;
        while std::time::Instant::now() < deadline {
            let actions = control.poll(&mut shell);
            // `version` changes nothing: at most the "draw again" marker.
            assert!(actions.iter().all(|a| matches!(a, Action::Handled)), "{actions:?}");
            if let Ok(line) = rx.try_recv() {
                response = Some(line);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let response = response.expect("no reply from control socket");
        assert!(Reply::parse(response.trim()).unwrap().ok);
    }
}
