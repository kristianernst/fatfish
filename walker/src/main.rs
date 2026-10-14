//! `fatfish-walker`: the focused X11 window as the Mac probe's JSON.
//! The core `fatfish` binary does not link this crate.

#[cfg(target_os = "linux")]
mod rules;
#[cfg(target_os = "linux")]
mod walk;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
use std::io::{self, Write};
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use serde::Serialize;

#[cfg(target_os = "linux")]
use walk::tree;
#[cfg(target_os = "linux")]
use x11::{focus, is_fatfish, wait_for_chord};

#[cfg(target_os = "linux")]
#[derive(Serialize)]
struct Wire<'a> {
    v: u8,
    app: String,
    bundle: String,
    nodes: &'a [walk::Node],
}

fn main() {
    std::process::exit(run());
}

#[cfg(not(target_os = "linux"))]
fn run() -> i32 {
    eprintln!("Window capture needs Linux.");
    1
}

#[cfg(target_os = "linux")]
fn run() -> i32 {
    linux().unwrap_or_else(|line| {
        if !line.is_empty() {
            eprintln!("{line}");
        }
        if line.starts_with("Unknown") { 64 } else { 1 }
    })
}

#[cfg(target_os = "linux")]
fn linux() -> Result<i32, String> {
    let mut grab = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--grab" => grab = true,
            "-h" | "--help" => {
                println!(
                    "Usage: fatfish-walker [--grab]\n\n\
                     Print the focused window as JSON. fatfish capture-window runs this."
                );
                return Ok(0);
            }
            other => {
                return Err(format!(
                    "Unknown option: {other}. See fatfish capture-window --help"
                ));
            }
        }
    }
    if grab {
        wait_for_chord()?;
    }
    let addr = rules::session_bus_address()?;
    let focused = focus()?;
    if is_fatfish(&focused.class, &focused.instance) {
        return Err("The focused window is fatfish.".into());
    }
    let walked = zbus::block_on(tree(&addr, &focused))?;
    stall();
    let exists = |id: &str| rules::desktop_file(id).is_some();
    let sandbox = rules::read_sandbox(focused.pid);
    let bundle = rules::bundle_id(
        sandbox.as_deref(),
        &focused.gtk_id,
        &focused.kde,
        &focused.class,
        exists,
    );
    let named = rules::desktop_file(&bundle).and_then(|path| rules::desktop_name(&path));
    let app = rules::app_name(
        named.as_deref(),
        &walked.app,
        &focused.instance,
        &focused.class,
    );
    let wire = Wire {
        v: 1,
        app,
        bundle,
        nodes: &walked.nodes,
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &wire).map_err(|e| e.to_string())?;
    out.write_all(b"\n").map_err(|e| e.to_string())?;
    Ok(0)
}

/// Debug-only test hook. `FATFISH_WALKER_STALL` names a file written after
/// the walk; the process waits until `path.done` exists so the synthetic
/// proof can pause the window source before fatfish ingests. A release
/// build ignores it.
#[cfg(all(target_os = "linux", debug_assertions))]
fn stall() {
    let Ok(path) = std::env::var("FATFISH_WALKER_STALL") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let _ = std::fs::write(&path, b"walked");
    let done = format!("{path}.done");
    for _ in 0..200 {
        if Path::new(&done).exists() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(all(target_os = "linux", not(debug_assertions)))]
fn stall() {}
