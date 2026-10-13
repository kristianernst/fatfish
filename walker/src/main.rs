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
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use serde::Serialize;

#[cfg(target_os = "linux")]
use rules::{Source, source_file, source_message};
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
    let mut home = None;
    let mut grab = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--home" => {
                home = Some(PathBuf::from(args.next().ok_or_else(|| {
                    "--home needs a value, for example --home DIR".to_string()
                })?));
            }
            "--grab" => grab = true,
            "-h" | "--help" => {
                println!(
                    "Usage: fatfish-walker [--home DIR] [--grab]\n\n\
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
    let journal = journal_dir(home.as_deref())?;
    // Off or paused: no key grab, no focus read, no walk.
    require(&journal)?;
    if grab {
        wait_for_chord()?;
        require(&journal)?;
    }
    let addr = rules::session_bus_address()?;
    let focused = focus()?;
    if is_fatfish(&focused.class, &focused.instance) {
        return Err("The focused window is fatfish.".into());
    }
    let walked = zbus::block_on(tree(&addr, &focused))?;
    stall();
    require(&journal)?;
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

#[cfg(target_os = "linux")]
fn require(journal: &Path) -> Result<(), String> {
    match source_file(journal) {
        Source::On => Ok(()),
        other => Err(source_message(other).into()),
    }
}

#[cfg(target_os = "linux")]
fn journal_dir(home: Option<&Path>) -> Result<PathBuf, String> {
    let from_env = std::env::var_os("FATFISH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if let Some(home) = home.map(Path::to_path_buf).or(from_env) {
        let home =
            std::path::absolute(&home).map_err(|_| "The home path is not usable.".to_string())?;
        return Ok(home.join("agents"));
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or_else(|| "No home directory on this machine.".to_string())?;
    Ok(data.join("fatfish/agents"))
}

/// Debug-only test hook. `FATFISH_WALKER_STALL` names a file written after
/// the walk; the process waits until `path.done` exists so the synthetic
/// proof can pause consent before the second read. A release build ignores it.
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
