//! Shared test harness for CLI integration tests: exclusive `0700` temp homes,
//! clean environment isolation, piped execution, and native `openpty` runners.

#![allow(dead_code)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Exclusive `0700` temporary root removed on drop.
pub struct TempHome(PathBuf);

impl TempHome {
    /// Creates an exclusive `0700` directory under `temp_dir` without removing
    /// any pre-existing predictable path first.
    pub fn new(tag: &str) -> Self {
        let mut last = String::new();
        for attempt in 0..32u32 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let name = format!("fatfish-it-{tag}-{}-{seq}-{attempt}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Self(fs::canonicalize(dir).unwrap()),
                Err(err) => last = err.to_string(),
            }
        }
        panic!("exclusive temp home for {tag}: {last}");
    }

    pub fn root(&self) -> &Path {
        &self.0
    }

    pub fn home(&self) -> PathBuf {
        self.0.join("h")
    }

    /// `fatfish` with `HOME` pointing at the temp root and host XDG / `FATFISH_HOME` cleared.
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fatfish"));
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("FATFISH_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CACHE_HOME")
            // Collector-specific overrides can point outside HOME.
            .env_remove("HISTFILE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("CURSOR_CONFIG_DIR")
            .env_remove("AIDER_INPUT_HISTORY_FILE");
        command
    }
}

impl std::ops::Deref for TempHome {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<Path> for TempHome {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for TempHome {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Run {
    pub fn lines(&self) -> Vec<&str> {
        self.out.lines().collect()
    }

    pub fn json(&self) -> Vec<Value> {
        self.out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub fn first_json(&self) -> Value {
        serde_json::from_str(self.out.lines().next().unwrap_or("")).unwrap_or_else(|e| {
            panic!(
                "invalid JSON ({e}): stdout={:?} stderr={:?}",
                self.out, self.err
            )
        })
    }

    pub fn json_code(&self) -> Option<String> {
        let line = self.out.lines().next()?;
        let v: Value = serde_json::from_str(line).ok()?;
        v.get("code").and_then(Value::as_str).map(str::to_owned)
    }
}

pub fn cloexec(fd: i32) {
    // SAFETY: `fd` is a descriptor this test just opened and still owns.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(flags >= 0);
    // SAFETY: `fd` is still open; F_SETFD changes only its descriptor flags.
    let set = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    assert_eq!(set, 0);
}

fn open_pty() -> (File, File) {
    let (mut master, mut slave) = (0, 0);
    let null = std::ptr::null_mut();
    // SAFETY: openpty writes two new descriptors into `master` and `slave`;
    // the name, termios, and winsize pointers may be null.
    let opened = unsafe { libc::openpty(&mut master, &mut slave, null, null.cast(), null.cast()) };
    assert_eq!(opened, 0);
    cloexec(master);
    cloexec(slave);
    // SAFETY: both descriptors were just opened and are owned only here.
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

/// Runs `command` with piped stdin/stderr and either a pipe or a pseudo-terminal on stdout.
pub fn run_command(mut command: Command, stdin: &str, tty: bool) -> Run {
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    let mut terminal = None;
    if tty {
        let (mut master, slave) = open_pty();
        command.stdout(slave.try_clone().unwrap());
        // macOS drops unread terminal output when the last slave closes, so the
        // master is read while the child runs and the slave stays open here
        // until a NUL written after the child's exit marks the end.
        let reader = std::thread::spawn(move || {
            let (mut out, mut chunk) = (Vec::new(), [0u8; 4096]);
            while out.last() != Some(&0) {
                let n = master.read(&mut chunk).unwrap();
                assert_ne!(n, 0, "the terminal closed before the end mark");
                out.extend_from_slice(&chunk[..n]);
            }
            out.pop();
            out
        });
        terminal = Some((slave, reader));
    } else {
        command.stdout(Stdio::piped());
    }
    let mut child = command.spawn().unwrap();
    drop(command);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let code = child.wait().unwrap().code().unwrap_or(-1);
    let mut out = Vec::new();
    match (terminal, child.stdout.take()) {
        (Some((mut slave, reader)), _) => {
            slave.write_all(b"\0").unwrap();
            out = reader.join().unwrap();
        }
        (None, Some(mut pipe)) => drop(pipe.read_to_end(&mut out).unwrap()),
        (None, None) => unreachable!(),
    }
    Run {
        code,
        out: String::from_utf8(out).unwrap().replace('\r', ""),
        err,
    }
}

/// Runs `command` attached to a real interactive PTY with its own session and controlling
/// `/dev/tty`, writing `tty_input` into the PTY master.
pub fn run_interactive_pty(mut command: Command, tty_input: &str) -> (i32, String) {
    let (mut master, mut slave) = open_pty();
    let mut master_reader = master.try_clone().unwrap();
    command
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    // SAFETY: `pre_exec` runs only async-signal-safe `setsid` and `ioctl(TIOCSCTTY)`
    // in the forked child before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            #[allow(clippy::useless_conversion)]
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY.into(), 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut pending = tty_input.as_bytes().to_vec();
    let reader = std::thread::spawn(move || {
        let (mut out, mut chunk) = (Vec::new(), [0u8; 4096]);
        while out.last() != Some(&0) {
            match master_reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    out.extend_from_slice(&chunk[..n]);
                    if !pending.is_empty() && out.windows(2).any(|w| w == b": ") {
                        let _ = master.write_all(&pending);
                        pending.clear();
                    }
                }
            }
        }
        if out.last() == Some(&0) {
            out.pop();
        }
        out
    });
    let mut child = command.spawn().unwrap();
    drop(command);
    let code = child.wait().unwrap().code().unwrap_or(-1);
    let _ = slave.write_all(b"\0");
    drop(slave);
    let out = reader.join().unwrap();
    (code, String::from_utf8_lossy(&out).replace('\r', ""))
}
