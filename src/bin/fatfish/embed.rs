//! `fatfish embed`: runtime/model installation, keyless embed worker, and background backfill.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Error};
use fatfish::journal::RUNTIME_TELEMETRY_OFF;
use serde_json::json;

use super::{Cli, Fail, Ordered, emit, error_json, say};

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

fn spawn_null_group(mut cmd: Command) -> Option<Child> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()
}

impl Cli {
    fn embed_fail(&self, code: &str, message: &str) -> Result<u8, Fail> {
        eprintln!("{message}");
        if self.json {
            say(&error_json(code, false, None))?;
        }
        Ok(2)
    }

    fn embed_ready_exe(&self) -> Option<(PathBuf, PathBuf)> {
        let paths = self.paths.as_ref()?;
        let model = fatfish::journal::model_dir(&paths.key);
        let runtime =
            fatfish::journal::runtime_dir(&paths.key).join(fatfish::journal::runtime_file());
        let has_runtime = runtime.is_file()
            || std::env::var_os("FATFISH_ORT_LIB").is_some_and(|p| Path::new(&p).is_file());
        if !fatfish::journal::model_installed(&model) || !has_runtime {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        Some((exe, model))
    }

    pub(super) fn embed(&self, wait: Duration) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("resolved");
        let dest = fatfish::journal::model_dir(&paths.key);
        if let Some(source) = self.args.one("--install-runtime") {
            let runtime = fatfish::journal::runtime_dir(&paths.key);
            match fatfish::journal::install_runtime(&runtime, Path::new(source)) {
                Ok(()) => {
                    if self.args.json {
                        emit(Ordered(&[
                            ("v", json!(1)),
                            ("ok", json!(true)),
                            ("runtime_installed", json!(true)),
                        ]))?;
                    } else {
                        say("Runtime installed.")?;
                    }
                }
                Err(message) => return self.embed_fail("runtime_install_failed", &message),
            }
            if self.args.one("--install-model").is_none() {
                return Ok(0);
            }
        }
        if let Some(source) = self.args.one("--install-model") {
            return match fatfish::journal::install_model(&dest, Path::new(source)) {
                Ok(()) => {
                    if self.args.json {
                        emit(Ordered(&[
                            ("v", json!(1)),
                            ("ok", json!(true)),
                            ("model_installed", json!(true)),
                        ]))?;
                    } else {
                        say("Model installed.")?;
                    }
                    Ok(0)
                }
                Err(message) => self.embed_fail("model_install_failed", &message),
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
                return self.embed_fail("embed_model_missing", "embedding model is not installed");
            }
            if !fatfish::journal::embedding_runtime(&dest) {
                return self.embed_fail(
                    "embed_runtime_missing",
                    "embedding runtime is not installed",
                );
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
                return self.embed_fail("embed_worker_failed", &message);
            }
            return Ok(0);
        }
        if !fatfish::journal::model_installed(&dest) {
            eprintln!("embedding model is not installed; using bm25 only");
            if self.args.json {
                emit(Ordered(&[
                    ("v", json!(1)),
                    ("ok", json!(true)),
                    ("embedded", json!(0)),
                    ("reason", json!("model_not_installed")),
                ]))?;
            }
            return Ok(0);
        }
        if !fatfish::journal::embedding_runtime(&dest) {
            eprintln!("embedding runtime is not installed; using bm25 only");
            if self.args.json {
                emit(Ordered(&[
                    ("v", json!(1)),
                    ("ok", json!(true)),
                    ("embedded", json!(0)),
                    ("reason", json!("runtime_not_installed")),
                ]))?;
            }
            return Ok(0);
        }
        let clock = Rc::new(MonotonicClock::default());
        let stored = Engine::backfill(paths, clock, wait)?;
        if self.args.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("embedded", json!(stored)),
            ]))?;
        } else {
            say(&format!("Embedded {stored} items."))?;
        }
        Ok(0)
    }

    /// Spawns the detached keyless `embed --worker` when model+runtime are present and no
    /// worker is currently serving. Returns the child so long-lived callers (`rpc`) can reap it.
    pub(super) fn spawn_worker_if_needed(&self) -> Option<Child> {
        let (exe, model) = self.embed_ready_exe()?;
        if fatfish::journal::embed_worker_ready(&model) {
            return None;
        }
        spawn_null_group(fatfish::journal::embed_worker_command(
            &exe,
            self.args.home.as_deref(),
        ))
    }

    /// Spawns one detached `embed --backfill` pass when model+runtime are present.
    /// Returns the child so long-lived callers (`rpc`) can coalesce and reap it.
    pub(super) fn spawn_backfill(&self) -> Option<Child> {
        let (exe, _) = self.embed_ready_exe()?;
        spawn_null_group(backfill_command(&exe, self.args.home.as_deref()))
    }

    /// For short-lived one-shot CLI write commands: ensures the keyless worker is running
    /// and starts one detached `embed --backfill` pass before the CLI exits.
    pub(super) fn embed_later(&self) {
        let _ = self.spawn_worker_if_needed();
        let _ = self.spawn_backfill();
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

    #[test]
    fn embed_messages_have_no_trailing_newline_before_say() {
        let src = include_str!("embed.rs");
        // Split needle so this test literal does not match itself.
        let needle = concat!("say(", "\"", "Runtime installed.", "\\", "n");
        assert!(!src.contains(needle));
        let needle2 = concat!("say(", "\"", "Model installed.", "\\", "n");
        assert!(!src.contains(needle2));
        let needle3 = concat!("Embedded {stored} items.", "\\", "n");
        assert!(!src.contains(needle3));
    }
}
