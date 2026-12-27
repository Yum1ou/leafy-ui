//! `leafyctl` — talk to a running LeafyUI session.
//!
//! Usage:
//!   leafyctl glass                 # show glass settings
//!   leafyctl glass refraction 0.8  # stronger bend
//!   leafyctl glass dispersion 0.12 # more colour split
//!   leafyctl theme seed "#7c9cff"
//!   leafyctl theme mode light
//!   leafyctl bar main edge left
//!   leafyctl bar main autohide on
//!   leafyctl module off tray
//!   leafyctl launcher
//!   leafyctl notify "Hello" "from the terminal"
//!   leafyctl stats
//!
//! The reply is JSON on stdout; the exit status is 0 for ok, 1 for an error
//! reply, 2 when the session is unreachable.

use leafy_core::ipc::Reply;
use leafy_core::ipc::Request;
use leafy_core::paths;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const USAGE: &str = "\
leafyctl — control a running LeafyUI session

  leafyctl [-s SOCKET] <command> [args]

Commands:
  stats                         session and memory statistics
  theme [get|seed C|mode M|variant V|dynamic on|off]
  glass [get|<key> <value>]     blur_radius, refraction, dispersion,
                                thickness, tint_strength, opacity,
                                saturation, brightness, contrast, noise,
                                edge_softness, squircle, blur_passes
  bar <id> [get|<key> <value>]  edge, depth, align, length, floating,
                                autohide, reverse, gap, glass, monitor
  modules                       list modules with load state
  module <on|off> <kind>        enable/disable a module
  workspace <1-32>
  spawn <command...>
  launcher [query]
  settings [open|close]
  music [open|close]
  search [open|close]
  cc [open|close]
  tray [open|close|menu N|pick ID]
  alttab [next|prev|commit|cancel]
  decorcfg [key value]            mode, side, style, compact, autohide, tiled_bars,
                                border, rounding, dim_inactive,
                                dim_strength, inactive_opacity, frame_shadow
  frameshadow [on|off]          Glitter frame shadow for window Decor
  decorkick                     re-sync window decorations
  notify <title> <body>
  version | ping | reload | quit
";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print!("{USAGE}");
        std::process::exit(2);
    }
    // Strip the optional socket override first; it may appear anywhere.
    let mut socket = std::env::var_os("LEAFY_SOCKET")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(paths::control_socket);
    if let Some(pos) = args.iter().position(|a| a == "-s" || a == "--socket") {
        if pos + 1 < args.len() {
            socket = args[pos + 1].clone().into();
            args.drain(pos..=pos + 1);
        }
    }
    if args.is_empty() {
        print!("{USAGE}");
        std::process::exit(2);
    }
    match args[0].as_str() {
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            return;
        }
        "--version" | "version" => {
            println!("leafyctl {}", leafy_core::VERSION);
            return;
        }
        _ => {}
    }

    let line = args.join(" ");
    // Validate locally first: a typo should not even reach the session.
    if let Err(err) = Request::parse(&line) {
        eprintln!("leafyctl: {err}");
        std::process::exit(1);
    }

    let stream = match UnixStream::connect(&socket) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "leafyctl: cannot reach LeafyUI at {} ({err}). Is the session running?",
                socket.display()
            );
            std::process::exit(2);
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    {
        let mut writer = &stream;
        if let Err(err) = writeln!(writer, "{line}") {
            eprintln!("leafyctl: write failed: {err}");
            std::process::exit(2);
        }
    }

    let mut response = String::new();
    let mut reader = BufReader::new(&stream);
    if let Err(err) = reader.read_line(&mut response) {
        eprintln!("leafyctl: no reply: {err}");
        std::process::exit(2);
    }
    match Reply::parse(response.trim()) {
        Some(reply) if reply.ok => {
            println!("{}", reply.data.to_json());
        }
        Some(reply) => {
            let message = reply
                .data
                .get("error")
                .and_then(|e| e.str())
                .unwrap_or("request failed");
            eprintln!("leafyctl: {message}");
            std::process::exit(1);
        }
        None => {
            eprintln!("leafyctl: malformed reply: {}", response.trim());
            std::process::exit(1);
        }
    }
}
