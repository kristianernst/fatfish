//! `fatfish embed`: runtime/model installation, keyless embed worker, and background backfill.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Error};
use fatfish::journal::RUNTIME_TELEMETRY_OFF;

use super::{Cli, Fail, say};

/// The background `embed --backfill`. It sets ORT_DISABLE_TELEMETRY itself
/// too, so the child that loads ONNX Runtime has it from its first
/// instruction, whatever its own `main` does.
fn backfill_command(exe: &Path, home: Option<&Path>) -> Command {
    let mut child = Command::new(exe);
    child.args(["embed", "--backfill"]);
    if let Some(home) = home {
        child.arg("--home").arg(home);
    }
    child.env(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1);
    child
}

fn spawn_detached(mut cmd: Command) {
    if let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    {
        let _ = std::thread::Builder::new()
            .name("ff-reap-embed".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

impl Cli {
    pub(super) fn embed(&self, wait: Duration) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("resolved");
        let dest = fatfish::journal::model_dir(&paths.key);
        if let Some(source) = self.args.one("--install-runtime") {
            let runtime = fatfish::journal::runtime_dir(&paths.key);
            match fatfish::journal::install_runtime(&runtime, Path::new(source)) {
                Ok(()) => say("Runtime installed.\n")?,
                Err(message) => {
                    eprintln!("{message}");
                    return Ok(2);
                }
            }
            if self.args.one("--install-model").is_none() {
                return Ok(0);
            }
        }
        if let Some(source) = self.args.one("--install-model") {
            return match fatfish::journal::install_model(&dest, Path::new(source)) {
                Ok(()) => {
                    say("Model installed.\n")?;
                    Ok(0)
                }
                Err(message) => {
                    eprintln!("{message}");
                    Ok(2)
                }
            };
        }
        if self.args.has("--idle-secs") && !self.args.has("--worker") {
            return Err(Fail::Usage(
                "--idle-secs only works with --worker. See fatfish embed --help".into(),
            ));
        }
        if self.args.has("--worker") {
            if self.args.has("--backfill") {
                return Err(Fail::Usage(
                    "--worker cannot be combined with --backfill. See fatfish embed --help".into(),
                ));
            }
            let idle_secs = self
                .args
                .number(
                    "--idle-secs",
                    1..=3600,
                    "--idle-secs must be 1 to 3600, for example --idle-secs 90",
                )?
                .unwrap_or(fatfish::journal::DEFAULT_IDLE_SECS);
            if !fatfish::journal::model_installed(&dest) {
                eprintln!("embedding model is not installed");
                return Ok(2);
            }
            if !fatfish::journal::embedding_runtime(&dest) {
                eprintln!("embedding runtime is not installed");
                return Ok(2);
            }
            // Keyless privilege separation: never open agents.key or journal.db.
            let base_dir = paths
                .key
                .parent()
                .ok_or(Fail::Engine(Error::of("internal")))?;
            if let Err(message) = fatfish::journal::run_embed_worker(base_dir, idle_secs) {
                if message == "embed_worker_already_running" {
                    return Ok(0);
                }
                eprintln!("{message}");
                return Ok(2);
            }
            return Ok(0);
        }
        if !fatfish::journal::model_installed(&dest) {
            eprintln!("embedding model is not installed; using bm25 only");
            return Ok(0);
        }
        if !fatfish::journal::embedding_runtime(&dest) {
            eprintln!("embedding runtime is not installed; using bm25 only");
            return Ok(0);
        }
        let clock = Rc::new(MonotonicClock::default());
        let stored = Engine::backfill(paths, clock, wait)?;
        say(&format!("Embedded {stored} items.\n"))?;
        Ok(0)
    }

    /// With a model and runtime installed, ensures the detached keyless
    /// `embed --worker` is running and starts a detached `embed --backfill`
    /// to encode what was just stored without blocking the command.
    pub(super) fn embed_later(&self) {
        let Some(paths) = &self.paths else {
            return;
        };
        let model = fatfish::journal::model_dir(&paths.key);
        let runtime =
            fatfish::journal::runtime_dir(&paths.key).join(fatfish::journal::runtime_file());
        let has_runtime = runtime.is_file()
            || std::env::var_os("FATFISH_ORT_LIB").is_some_and(|p| Path::new(&p).is_file());
        if !fatfish::journal::model_installed(&model) || !has_runtime {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if !fatfish::journal::embed_worker_ready(&model) {
            spawn_detached(fatfish::journal::embed_worker_command(
                &exe,
                self.args.home.as_deref(),
            ));
        }
        spawn_detached(backfill_command(&exe, self.args.home.as_deref()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The background child that loads ONNX Runtime is started with
    /// ORT_DISABLE_TELEMETRY=1 in its own environment.
    #[test]
    fn the_backfill_child_turns_runtime_telemetry_off() {
        for home in [None, Some(Path::new("/tmp/fatfish-home"))] {
            let child = backfill_command(Path::new("/bin/fatfish"), home);
            let envs: Vec<_> = child.get_envs().collect();
            assert!(
                envs.contains(&(
                    std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.0),
                    Some(std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.1))
                )),
                "{envs:?}"
            );
            assert_eq!(RUNTIME_TELEMETRY_OFF, ("ORT_DISABLE_TELEMETRY", "1"));
            let args: Vec<_> = child.get_args().collect();
            assert_eq!(&args[..2], ["embed", "--backfill"]);
            assert_eq!(args.len(), if home.is_some() { 4 } else { 2 });
        }
    }

    #[test]
    fn the_worker_child_turns_runtime_telemetry_off_and_passes_home() {
        for home in [None, Some(Path::new("/tmp/fatfish-home"))] {
            let child = fatfish::journal::embed_worker_command(Path::new("/bin/fatfish"), home);
            let envs: Vec<_> = child.get_envs().collect();
            assert!(
                envs.contains(&(
                    std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.0),
                    Some(std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.1))
                )),
                "{envs:?}"
            );
            let args: Vec<_> = child.get_args().collect();
            assert_eq!(&args[..2], ["embed", "--worker"]);
            assert_eq!(args.len(), if home.is_some() { 4 } else { 2 });
        }
    }
}
