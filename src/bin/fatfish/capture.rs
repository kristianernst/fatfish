//! `fatfish capture` and `fatfish capture-window`: window text/appshot capture
//! and `fatfish-walker` invocation.

use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;

use fatfish::appshot::{self, ParsedCapture};
use fatfish::engine::{AppshotStore, Engine, Error, Hold, Line, Reject, Status, Window};
use fatfish::ids::Feeder;
use serde_json::json;
use zeroize::Zeroizing;

use super::{Cli, Fail, MAX_INPUT_BYTES, Ordered, copy, emit, say, terminal_stdin};

const MAX_IMAGE_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_WALKER_STDERR_BYTES: u64 = 256 * 1024;
/// The walker's exit when nothing is in front.
const WALKER_NO_WINDOW: i32 = 2;

struct WalkerOutput {
    status: ExitStatus,
    stdout: Zeroizing<Vec<u8>>,
    stderr: Vec<u8>,
    stdout_overflow: bool,
}

impl Cli {
    /// The window in front (X11 or Wayland), via `fatfish-walker`, then the same store as `capture`.
    pub(super) fn capture_window(
        &self,
        open: impl Fn() -> Result<Engine, Error>,
    ) -> Result<u8, Fail> {
        // Off or paused: do not start a walk or probe desktop D-Bus services.
        if let Some(line) = journal_window(&open()?)? {
            eprintln!("{line}");
            return Ok(1);
        }
        let mut cmd = walker_cmd().ok_or_else(|| {
            Fail::Usage("Could not run fatfish-walker. See fatfish capture-window --help".into())
        })?;
        if self.args.has("--grab") {
            cmd.arg("--grab");
        }
        let out = run_walker(&mut cmd, MAX_INPUT_BYTES).map_err(|_| {
            Fail::Usage("Could not run fatfish-walker. See fatfish capture-window --help".into())
        })?;
        if !out.stderr.is_empty() {
            let _ = std::io::stderr().write_all(&out.stderr);
        }
        if out.stdout_overflow {
            return self.store_window(&out.stdout, open);
        }
        if !out.status.success() {
            let code = out.status.code();
            if no_window_in_front(code) {
                notice("Nothing captured", "No window in front");
            }
            // This process uses 2 for engine errors, so the walker's code is not forwarded.
            let code = match code {
                Some(WALKER_NO_WINDOW) => 1,
                Some(code) => u8::try_from(code).unwrap_or(1),
                None => 1,
            };
            return Ok(code);
        }
        // Again before ingest, so a pause during the walk stores nothing.
        if let Some(line) = journal_window(&open()?)? {
            eprintln!("{line}");
            return Ok(1);
        }
        let code = self.store_window(&out.stdout, open)?;
        if code == 0 && !self.args.has("--dry-run") {
            notice("Captured", &captured_body(&out.stdout));
        }
        Ok(code)
    }

    /// One window capture from the app's accessibility tree on stdin (`engine::Window`),
    /// or with `--image`, a paired appshot payload routed through the 4-layer redaction pipeline.
    pub(super) fn capture(&self, open: impl FnOnce() -> Result<Engine, Error>) -> Result<u8, Fail> {
        if self.args.has("--image") {
            return self.capture_image(open);
        }
        terminal_stdin("capture", "a window as JSON")?;
        let mut input = Zeroizing::new(Vec::new());
        let read = std::io::stdin()
            .take(MAX_INPUT_BYTES + 1)
            .read_to_end(&mut input);
        read.map_err(|_| Error::of("internal"))?;
        self.store_window(&input, open)
    }

    fn capture_image(&self, open: impl FnOnce() -> Result<Engine, Error>) -> Result<u8, Fail> {
        terminal_stdin("capture", "a window as JSON")?;
        let mut input = Zeroizing::new(Vec::new());
        let read = std::io::stdin()
            .take(MAX_IMAGE_INPUT_BYTES + 1)
            .read_to_end(&mut input);
        read.map_err(|_| Error::of("internal"))?;
        let parsed = if input.len() as u64 > MAX_IMAGE_INPUT_BYTES {
            Err(Reject::from("batch_too_large"))
        } else {
            appshot::parse_capture_payload(&input)
        };
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(reject) => return self.report(&[Status::Rejected(reject)]),
        };
        match parsed {
            ParsedCapture::Appshot(appshot_input) => {
                let prepared = appshot::prepare_appshot(*appshot_input);
                if self.args.has("--dry-run") {
                    return match prepared {
                        Ok(prep) if self.json => {
                            emit(Ordered(&[
                                ("v", json!(1)),
                                ("locator", json!(prep.locator)),
                                ("text", json!(prep.text.as_str())),
                                ("mime_type", json!(prep.mime_type)),
                                ("width", json!(prep.stored_width)),
                                ("height", json!(prep.stored_height)),
                                ("encoded_bytes", json!(prep.image_bytes.len())),
                                ("opaque_masks", json!(prep.opaque_masks.len())),
                            ]))?;
                            Ok(0)
                        }
                        Ok(prep) => {
                            say(&format!(
                                "{} ({} {}x{}, {} masks)\n\n{}",
                                prep.locator,
                                prep.mime_type,
                                prep.stored_width,
                                prep.stored_height,
                                prep.opaque_masks.len(),
                                prep.text.as_str(),
                            ))?;
                            Ok(0)
                        }
                        Err(reject) => self.report(&[Status::Rejected(reject)]),
                    };
                }
                let prep = match prepared {
                    Ok(prep) => prep,
                    Err(reject) => return self.report(&[Status::Rejected(reject)]),
                };
                match open()?.store_appshot_with_near_dup(&prep, false)? {
                    (AppshotStore::Paired(id), near_duplicate_of) => {
                        self.note_stored(1);
                        if self.json {
                            let mut fields = vec![
                                ("v", json!(1)),
                                ("line", json!(1)),
                                ("status", json!("ok")),
                                ("id", json!(id)),
                                ("image", json!(true)),
                                ("mime_type", json!(prep.mime_type)),
                                ("width", json!(prep.stored_width)),
                                ("height", json!(prep.stored_height)),
                                ("opaque_masks", json!(prep.opaque_masks.len())),
                            ];
                            if let Some(earlier) = near_duplicate_of {
                                fields.push(("near_duplicate_of", json!(earlier)));
                            }
                            emit(Ordered(&fields))?;
                        } else if let Some(title) = window_title(&prep.text) {
                            say(&captured_sentence(&prep.locator, title))?;
                        } else {
                            say("Stored 1, 0 duplicates, 0 rejected.")?;
                        }
                        Ok(0)
                    }
                    (AppshotStore::TextOnlyFallback(id), _) => self.report(&[Status::Ok(id)]),
                    (AppshotStore::Status(status), _) => self.report(&[status]),
                }
            }
            ParsedCapture::TextOnly {
                locator,
                reference,
                text,
                image_dropped,
            } => {
                let line = match Line::new(
                    Feeder::Window,
                    text.clone(),
                    reference.as_deref(),
                    Some(&locator),
                ) {
                    Ok(line) => line,
                    Err(reject) => return self.report(&[Status::Rejected(reject)]),
                };
                if self.args.has("--dry-run") {
                    if self.json {
                        emit(Ordered(&[
                            ("v", json!(1)),
                            ("locator", json!(locator)),
                            ("text", json!(text.as_str())),
                            ("image", json!(false)),
                            ("image_dropped", json!(image_dropped)),
                        ]))?;
                    } else {
                        say(&format!(
                            "{locator} (text only: {image_dropped})\n\n{}",
                            text.as_str()
                        ))?;
                    }
                    return Ok(0);
                }
                match open()?.store(&line)? {
                    Status::Ok(id) => {
                        self.note_stored(1);
                        if self.json {
                            emit(Ordered(&[
                                ("v", json!(1)),
                                ("line", json!(1)),
                                ("status", json!("ok")),
                                ("id", json!(id)),
                                ("image", json!(false)),
                                ("image_dropped", json!(image_dropped)),
                            ]))?;
                        } else {
                            eprintln!("{}", copy::error(image_dropped));
                            if let Some(title) = window_title(&text) {
                                say(&captured_sentence(&locator, title))?;
                            } else {
                                say("Stored 1, 0 duplicates, 0 rejected.")?;
                            }
                        }
                        Ok(0)
                    }
                    Status::Dup(id) if self.json => {
                        if let Some(id) = id {
                            emit(Ordered(&[
                                ("v", json!(1)),
                                ("line", json!(1)),
                                ("status", json!("dup")),
                                ("id", json!(id)),
                                ("image", json!(false)),
                                ("image_dropped", json!(image_dropped)),
                            ]))?;
                        } else {
                            emit(Ordered(&[
                                ("v", json!(1)),
                                ("line", json!(1)),
                                ("status", json!("dup")),
                                ("image", json!(false)),
                                ("image_dropped", json!(image_dropped)),
                            ]))?;
                        }
                        Ok(0)
                    }
                    other => self.report(&[other]),
                }
            }
        }
    }

    fn store_window(
        &self,
        input: &[u8],
        open: impl FnOnce() -> Result<Engine, Error>,
    ) -> Result<u8, Fail> {
        let window = match input.len() as u64 > MAX_INPUT_BYTES {
            true => Err(Reject::from("batch_too_large")),
            false => Window::parse(input),
        };
        if self.args.has("--dry-run") {
            // The text of a refused capture is not echoed: it may hold what was refused.
            let checked = window.and_then(|w| w.clone().line().map(|_| w));
            return match checked {
                Ok(w) if self.json => {
                    emit(Ordered(&[
                        ("v", json!(1)),
                        ("locator", json!(w.locator)),
                        ("text", json!(w.text)),
                    ]))?;
                    Ok(0)
                }
                Ok(w) => {
                    say(&format!("{}\n\n{}", w.locator, w.text))?;
                    Ok(0)
                }
                Err(reject) => self.report(&[Status::Rejected(reject)]),
            };
        }
        let spoken = match self.json {
            true => None,
            false => window.as_ref().ok().and_then(|w| {
                window_title(&w.text).map(|title| captured_sentence(&w.locator, title))
            }),
        };
        if !self.json
            && window
                .as_ref()
                .is_ok_and(|w| window_title(&w.text).is_none())
        {
            say("Nothing captured. The window has no text.")?;
            return Ok(1);
        }
        let status = match window.and_then(Window::line) {
            Ok(line) => open()?.store(&line)?,
            Err(reject) => Status::Rejected(reject),
        };
        if let (false, Status::Ok(_), Some(line)) = (self.json, &status, spoken) {
            self.note_stored(1);
            say(&line)?;
            return Ok(0);
        }
        self.report(&[status])
    }
}

/// A desktop shortcut has no terminal, so stdout never reaches anyone.
/// The notification is extra: it does not replace the line or the exit.
fn notice(summary: &str, body: &str) {
    if std::io::stdout().is_terminal() {
        return;
    }
    #[cfg(target_os = "linux")]
    crate::desktop::notify(summary, body);
    #[cfg(not(target_os = "linux"))]
    let _ = (summary, body);
}

/// Every entry in a D-Bus address list must use a local `unix:` transport with a
/// `path=` or `abstract=` target. Refuses `tcp:`, `nonce-tcp:`, `unixexec:`, `ibus:`,
/// and any multi-entry list containing a non-`unix:` or malformed entry.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn unix_only_dbus_address(addr: &str) -> bool {
    let addr = addr.trim();
    if addr.is_empty() || addr.chars().any(char::is_control) {
        return false;
    }
    addr.split(';').all(|one| {
        let Some(rest) = one.trim().strip_prefix("unix:") else {
            return false;
        };
        if rest.is_empty() {
            return false;
        }
        let mut has_target = false;
        for pair in rest.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                return false;
            };
            if key.is_empty() || value.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return false;
            }
            if matches!(key, "path" | "abstract") {
                has_target = true;
            }
        }
        has_target
    })
}

/// Resolves validated `unix:` session bus addresses from `DBUS_SESSION_BUS_ADDRESS`,
/// or `$XDG_RUNTIME_DIR/bus` when unset. Any explicit non-`unix:` value returns empty.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn session_bus_addresses_from(
    env_addr: Option<&str>,
    xdg_runtime_dir: Option<&Path>,
) -> Vec<String> {
    if let Some(raw) = env_addr {
        if !unix_only_dbus_address(raw) {
            return Vec::new();
        }
        return raw
            .trim()
            .split(';')
            .map(|entry| entry.trim().to_owned())
            .collect();
    }
    let Some(dir) = xdg_runtime_dir.filter(|dir| dir.is_absolute()) else {
        return Vec::new();
    };
    let Some(bus) = dir.join("bus").to_str().map(str::to_owned) else {
        return Vec::new();
    };
    if bus.contains([',', ';']) {
        return Vec::new();
    }
    let candidate = format!("unix:path={bus}");
    if unix_only_dbus_address(&candidate) {
        vec![candidate]
    } else {
        Vec::new()
    }
}

fn no_window_in_front(code: Option<i32>) -> bool {
    code == Some(WALKER_NO_WINDOW)
}

/// First non-empty line of a window's text, which is what the terminal sentence quotes.
fn window_title(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn captured_sentence(locator: &str, title: &str) -> String {
    format!("Captured “{}” from {locator}.", quoted(title))
}

/// The quoted line: controls and bidi marks become spaces, and a line past 80 chars ends in "...".
fn quoted(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| {
            if crate::rows::is_terminal_hidden(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    match clean.chars().count() > 80 {
        true => {
            let mut cut: String = clean.chars().take(77).collect();
            cut.push_str("...");
            cut
        }
        false => clean,
    }
}

/// The app name only. The window title stays in the journal.
fn captured_body(raw: &[u8]) -> String {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return String::new();
    };
    flat(value.get("app").and_then(|v| v.as_str()).unwrap_or(""))
}

fn flat(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| {
            if crate::rows::is_terminal_hidden(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn journal_window(engine: &Engine) -> Result<Option<String>, Fail> {
    Ok(match engine.source_hold(Feeder::Window)? {
        None => None,
        Some(Hold::Paused) => Some(copy::source_line("window", true)),
        Some(Hold::Off) => Some(copy::source_line("window", false)),
    })
}

fn walker_cmd() -> Option<Command> {
    let exe = std::env::current_exe().ok()?;
    let path = resolve_sibling_walker(&exe)?;
    Some(Command::new(path))
}

/// Only runs a non-symlink, non-group/world-writable `fatfish-walker` sitting beside
/// the `fatfish` binary (never falling back to ambient `PATH`).
fn resolve_sibling_walker(current_exe: &Path) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = current_exe.parent() {
        dirs.push(dir.to_path_buf());
    }
    if let Ok(real) = fs::canonicalize(current_exe)
        && let Some(dir) = real.parent()
        && !dirs.iter().any(|existing| existing == dir)
    {
        dirs.push(dir.to_path_buf());
    }
    for dir in dirs {
        let candidate = dir.join("fatfish-walker");
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_file() && meta.permissions().mode() & 0o022 == 0 {
            return Some(candidate);
        }
    }
    None
}

/// Streams walker stdout up to `max_stdout + 1` bytes so a runaway or hostile walker
/// cannot exhaust memory before the 8 MiB ceiling is enforced.
fn run_walker(cmd: &mut Command, max_stdout: u64) -> std::io::Result<WalkerOutput> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout_pipe = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "missing walker stdout")
    })?;
    let stderr_pipe = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(MAX_WALKER_STDERR_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let mut stdout = Zeroizing::new(Vec::new());
    let read_res = stdout_pipe
        .by_ref()
        .take(max_stdout.saturating_add(1))
        .read_to_end(&mut stdout);
    drop(stdout_pipe);
    let stdout_overflow = stdout.len() as u64 > max_stdout;
    if stdout_overflow {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr = stderr_handle.join().unwrap_or_default();
    if !stdout_overflow {
        read_res?;
    }
    Ok(WalkerOutput {
        status,
        stdout,
        stderr,
        stdout_overflow,
    })
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::time::Duration;

    use fatfish::engine::{Ask, Paths};

    use super::*;

    #[test]
    fn captured_notice_names_the_app_only() {
        let body = |raw: &str| captured_body(raw.as_bytes());
        let titled = r#"{"v":1,"app":"Firefox","nodes":[{"title":"Release notes"}]}"#;
        assert_eq!(body(titled), "Firefox");
        assert!(!body(titled).contains("Release"));
        assert_eq!(
            body(r#"{"app":"Firefox","nodes":[{"title":"Release notes — Firefox"}]}"#),
            "Firefox"
        );
        assert_eq!(body(r#"{"app":"  Firefox  ","nodes":[]}"#), "Firefox");
        assert_eq!(body(r#"{"nodes":[{"title":"Release notes"}]}"#), "");
        assert_eq!(
            body(r#"{"app":"   ","nodes":[{"title":"Release notes"}]}"#),
            ""
        );
        assert_eq!(body("not json"), "");
        assert_eq!(WALKER_NO_WINDOW, fatfish_walker::EXIT_NO_WINDOW);
        let focused = fatfish_walker::exit_for(fatfish_walker::NO_FOCUSED_WINDOW);
        let unread = fatfish_walker::exit_for(fatfish_walker::NO_WINDOW_ACCESSIBILITY);
        assert_eq!(focused, WALKER_NO_WINDOW);
        assert_eq!(unread, WALKER_NO_WINDOW);
        assert!(no_window_in_front(Some(focused)));
        assert!(no_window_in_front(Some(unread)));
        assert!(!no_window_in_front(Some(fatfish_walker::exit_for(
            "No display on this machine."
        ))));
        assert_eq!(fatfish_walker::exit_for("Unknown option: --nope"), 64);
        let firefox =
            Window::parse(br#"{"v":1,"app":"Firefox","nodes":[{"title":"Release notes"}]}"#)
                .unwrap();
        let title = window_title(&firefox.text).unwrap();
        assert_eq!(title, "Release notes");
        assert_eq!(
            captured_sentence(&firefox.locator, title),
            "Captured “Release notes” from Firefox."
        );
        assert!(window_title("").is_none());
        assert!(window_title("\n  \n").is_none());
    }

    #[test]
    fn a_quoted_title_drops_controls_and_stays_within_80_chars() {
        let title = "\u{1b}]0;pwn\u{7}Release \u{1b}[31mnotes";
        let raw = serde_json::to_vec(&serde_json::json!({
            "v": 1,
            "app": "Firefox",
            "nodes": [{"title": title}],
        }))
        .unwrap();
        let window = Window::parse(&raw).unwrap();
        let line = window_title(&window.text).unwrap();
        let sentence = captured_sentence(&window.locator, line);
        assert!(sentence.chars().all(|c| !c.is_control()));
        assert_eq!(
            sentence,
            "Captured “ ]0;pwn Release  [31mnotes” from Firefox."
        );
        let long = "æ".repeat(81);
        let cut = quoted(&long);
        assert_eq!(cut.chars().count(), 80);
        assert!(cut.ends_with("..."));
        assert_eq!(cut.chars().filter(|c| *c == 'æ').count(), 77);
        assert_eq!(quoted(&"æ".repeat(80)).chars().count(), 80);
        assert!(!quoted(&"æ".repeat(80)).contains("..."));
        let rlo = serde_json::to_vec(&serde_json::json!({
            "v": 1,
            "app": "Firefox",
            "nodes": [{"title": "safe\u{202E}txt.exe"}],
        }))
        .unwrap();
        let spoofed = Window::parse(&rlo).unwrap();
        let sentence = captured_sentence("Firefox", window_title(&spoofed.text).unwrap());
        assert!(!sentence.contains('\u{202E}'));
        assert_eq!(sentence, "Captured “safe txt.exe” from Firefox.");
        let marks = "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}\u{200E}\u{200F}ok";
        assert_eq!(quoted(marks), "           ok");
        assert_eq!(quoted("\u{061C}ok"), " ok");
        assert_eq!(quoted("\u{2028}ok"), " ok");
        assert_eq!(quoted("\u{2029}ok"), " ok");
    }

    #[test]
    fn dbus_session_bus_validator_allows_only_unix_transports() {
        for good in [
            "unix:path=/tmp/bus",
            "unix:path=/run/user/1000/bus,guid=0123456789abcdef0123456789abcdef",
            "unix:abstract=/tmp/dbus-abc123",
            " unix:path=/a ; unix:path=/b ",
            "unix:path=/tmp/bus\n",
        ] {
            assert!(
                unix_only_dbus_address(good),
                "expected valid unix address: {good:?}"
            );
        }
        for bad in [
            "",
            "   ",
            "unix:",
            "unix:foo=bar",
            "unix:path=",
            "unix:path=/a;",
            ";unix:path=/a",
            "UNIX:path=/tmp/bus",
            "unix:path=/tmp/bus\0extra",
            "unix:path=/tmp/bus\nsecond",
            "tcp:host=127.0.0.1,port=1",
            "nonce-tcp:host=127.0.0.1,port=1,noncefile=/etc/passwd",
            "unixexec:path=/bin/sh,argv1=-c,argv2=id",
            "ibus:",
            "autolaunch:",
            "launchd:env=DBUS_LAUNCHD_SESSION_BUS_SOCKET",
            "systemd:/run/dbus",
            "unix:path=/a;tcp:host=127.0.0.1,port=1",
            "unix:path=/a;nonce-tcp:host=127.0.0.1,port=1",
            "unix:path=/a;unixexec:path=/bin/sh",
            "unix:path=/a;ibus:",
        ] {
            assert!(
                !unix_only_dbus_address(bad),
                "expected refusal for non-unix address: {bad:?}"
            );
        }
        assert_eq!(
            session_bus_addresses_from(Some(" unix:path=/a ; unix:abstract=/b "), None),
            vec!["unix:path=/a", "unix:abstract=/b"]
        );
        // An explicit non-unix DBUS_SESSION_BUS_ADDRESS must NOT fall back to XDG_RUNTIME_DIR.
        assert!(
            session_bus_addresses_from(
                Some("tcp:host=127.0.0.1,port=1"),
                Some(Path::new("/run/user/1000"))
            )
            .is_empty()
        );
        assert!(session_bus_addresses_from(Some(""), Some(Path::new("/run/user/1000"))).is_empty());
        assert_eq!(
            session_bus_addresses_from(None, Some(Path::new("/run/user/1000"))),
            vec!["unix:path=/run/user/1000/bus"]
        );
        assert!(session_bus_addresses_from(None, Some(Path::new("relative/dir"))).is_empty());
        assert!(session_bus_addresses_from(None, Some(Path::new("/run/user/a,b"))).is_empty());
        assert!(session_bus_addresses_from(None, None).is_empty());
    }

    #[test]
    fn resolve_sibling_walker_requires_safe_sibling_and_never_uses_path() {
        let dir =
            std::env::temp_dir().join(format!("fatfish-walker-resolve-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_exe = dir.join("fatfish");
        fs::write(&fake_exe, b"exe").unwrap();
        assert_eq!(resolve_sibling_walker(&fake_exe), None);

        let walker = dir.join("fatfish-walker");
        fs::write(&walker, b"walker").unwrap();
        fs::set_permissions(&walker, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            resolve_sibling_walker(&fake_exe).as_deref(),
            Some(walker.as_path())
        );

        // Group- or world-writable walker is refused.
        fs::set_permissions(&walker, fs::Permissions::from_mode(0o775)).unwrap();
        assert_eq!(resolve_sibling_walker(&fake_exe), None);
        fs::set_permissions(&walker, fs::Permissions::from_mode(0o757)).unwrap();
        assert_eq!(resolve_sibling_walker(&fake_exe), None);

        // Symlinked walker is refused.
        fs::remove_file(&walker).unwrap();
        let target = dir.join("real-walker");
        fs::write(&target, b"real").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&target, &walker).unwrap();
        assert_eq!(resolve_sibling_walker(&fake_exe), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_walker_caps_stdout_streaming_at_limit() {
        let mut small = Command::new("/bin/sh");
        small.args(["-c", "printf 'hello'"]);
        let out = run_walker(&mut small, 64).unwrap();
        assert!(out.status.success());
        assert!(!out.stdout_overflow);
        assert_eq!(out.stdout.as_slice(), b"hello");

        let mut huge = Command::new("/bin/sh");
        huge.args(["-c", "dd if=/dev/zero bs=1024 count=64 2>/dev/null"]);
        let out = run_walker(&mut huge, 1024).unwrap();
        assert!(out.stdout_overflow);
        assert_eq!(out.stdout.len(), 1025);
    }

    #[test]
    fn window_hold_lines_match_expected_copy() {
        assert_eq!(
            copy::source_line("window", false),
            "Window capture is off. Run fatfish source enable window."
        );
        assert_eq!(
            copy::source_line("window", true),
            "Window capture is paused. Run fatfish source resume window."
        );
    }

    #[test]
    fn journal_window_is_closed_unless_the_source_is_on() {
        use fatfish::clock::ManualClock;
        let dir = std::env::temp_dir().join(format!("fatfish-window-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::under(&dir).unwrap();
        let clock = Rc::new(ManualClock::new(0));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
        let mut engine = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        let off = "Window capture is off. Run fatfish source enable window.";
        let paused = "Window capture is paused. Run fatfish source resume window.";
        let hold = |engine: &Engine| match journal_window(engine) {
            Ok(line) => line,
            Err(_) => panic!("journal read failed"),
        };
        assert_eq!(hold(&engine).as_deref(), Some(off));
        engine.set_source(Feeder::Window, Ask::Enable).unwrap();
        assert_eq!(hold(&engine), None);
        engine.set_source(Feeder::Window, Ask::Pause).unwrap();
        assert_eq!(hold(&engine).as_deref(), Some(paused));
        engine.set_source(Feeder::Window, Ask::Disable).unwrap();
        assert_eq!(hold(&engine).as_deref(), Some(off));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_window_rejects_excluded_private_and_late_secret_before_opening_journal() {
        let cli = Cli {
            args: crate::Args::parse(&["capture".into(), "--json".into()])
                .ok()
                .unwrap(),
            json: true,
            paths: None,
            stored: std::cell::Cell::new(0),
        };
        let never_open = || -> Result<Engine, Error> {
            panic!("excluded, private, or secret captures must reject before opening the journal")
        };

        let excluded = br#"{"v":1,"app":"1Password","bundle":"com.1password.1password","nodes":[{"depth":0,"role":"AXWindow","title":"Vault"},{"depth":1,"role":"AXStaticText","value":"Entry"}]}"#;
        assert_eq!(cli.store_window(excluded, never_open).ok(), Some(1));

        let private = br#"{"v":1,"app":"Google Chrome","bundle":"com.google.Chrome","nodes":[{"depth":0,"role":"AXWindow","title":"Docs - Google Chrome (Incognito)"},{"depth":1,"role":"AXStaticText","value":"Private"}]}"#;
        assert_eq!(cli.store_window(private, never_open).ok(), Some(1));

        let pad = "benign text line\n".repeat(2500);
        let late_secret = serde_json::to_vec(&serde_json::json!({
            "v": 1,
            "app": "TextEdit",
            "bundle": "com.apple.TextEdit",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "notes.txt - TextEdit"},
                {"depth": 1, "role": "AXTextArea", "value": format!("{pad}sk-proj-AbCdEfGhIjKlMnOpQrStUvWx_yz0123456789")}
            ]
        }))
        .unwrap();
        assert_eq!(cli.store_window(&late_secret, never_open).ok(), Some(1));
        assert_eq!(cli.stored.get(), 0);
    }
}
