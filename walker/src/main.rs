//! `fatfish-walker`: the focused X11 window as the Mac probe's JSON.
//! The core `fatfish` binary does not link this crate.

mod rules;
mod walk;
mod x11;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::Serialize;

use rules::{Source, source_file, source_message};
use walk::tree;
use x11::{focus, is_fatfish, wait_for_chord};

#[derive(Serialize)]
struct Wire<'a> {
    v: u8,
    app: String,
    bundle: String,
    nodes: &'a [walk::Node],
}

fn main() {
    let code = run().unwrap_or_else(|line| {
        if !line.is_empty() {
            eprintln!("{line}");
        }
        if line.starts_with("Unknown") { 64 } else { 1 }
    });
    std::process::exit(code);
}

fn run() -> Result<i32, String> {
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

fn require(journal: &Path) -> Result<(), String> {
    match source_file(journal) {
        Source::On => Ok(()),
        other => Err(source_message(other).into()),
    }
}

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

/// The proof flips consent after the walk and before this re-read.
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
