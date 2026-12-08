//! `fatfish capture` and `fatfish capture-window`: window text/appshot capture
//! and `fatfish-walker` invocation.

use std::io::{IsTerminal, Read, Write};
use std::process::Command;

use fatfish::appshot;
use fatfish::engine::{AppshotStore, Engine, Error, Hold, Reject, Status, Window};
use fatfish::ids::Feeder;
use serde_json::json;
use zeroize::Zeroizing;

use super::{Cli, Fail, MAX_INPUT_BYTES, Ordered, copy, emit, say, terminal_stdin};

const MAX_IMAGE_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// The walker's exit when nothing is in front.
const WALKER_NO_WINDOW: i32 = 2;

impl Cli {
    /// The window in front (X11 or Wayland), via `fatfish-walker`, then the same store as `capture`.
    pub(super) fn capture_window(
        &self,
        open: impl Fn() -> Result<Engine, Error>,
    ) -> Result<u8, Fail> {
        // Off or paused: do not start a walk.
        if let Some(line) = journal_window(&open()?)? {
            eprintln!("{line}");
            notice_hold(&line);
            return Ok(1);
        }
        let mut cmd = walker_cmd();
        if self.args.has("--grab") {
            cmd.arg("--grab");
        }
        let out = cmd.output().map_err(|_| {
            Fail::Usage("Could not run fatfish-walker. See fatfish capture-window --help".into())
        })?;
        if !out.stderr.is_empty() {
            let _ = std::io::stderr().write_all(&out.stderr);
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
            notice_hold(&line);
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
        let prepared = if input.len() as u64 > MAX_IMAGE_INPUT_BYTES {
            Err(Reject::from("batch_too_large"))
        } else {
            appshot::parse_capture_json(&input).and_then(appshot::prepare_appshot)
        };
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
        match open()?.store_appshot(&prep, false)? {
            AppshotStore::Paired(id) => {
                self.note_stored(1);
                if self.json {
                    emit(Ordered(&[
                        ("v", json!(1)),
                        ("line", json!(1)),
                        ("status", json!("ok")),
                        ("id", json!(id)),
                        ("image", json!(true)),
                        ("mime_type", json!(prep.mime_type)),
                        ("width", json!(prep.stored_width)),
                        ("height", json!(prep.stored_height)),
                        ("opaque_masks", json!(prep.opaque_masks.len())),
                    ]))?;
                } else if let Some(title) = window_title(&prep.text) {
                    say(&captured_sentence(&prep.locator, title))?;
                } else {
                    say("Stored 1, 0 duplicates, 0 rejected.")?;
                }
                Ok(0)
            }
            AppshotStore::TextOnlyFallback(id) => self.report(&[Status::Ok(id)]),
            AppshotStore::Status(status) => self.report(&[status]),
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

fn notice_hold(line: &str) {
    if off_notice(line) {
        notice("Window capture is off", "Turn it on in fatfish sources");
    }
}

fn off_notice(line: &str) -> bool {
    line == copy::source_line("window", false)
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
        .map(|c| if hidden(c) { ' ' } else { c })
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

/// C0/C1 controls, plus bidi marks and the line and paragraph separators.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200E}'
                | '\u{200F}'
        )
}

/// The app name only. The window title stays in the journal.
fn captured_body(raw: &[u8]) -> String {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return String::new();
    };
    flat(value.get("app").and_then(|v| v.as_str()).unwrap_or(""))
}

fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn journal_window(engine: &Engine) -> Result<Option<String>, Fail> {
    Ok(match engine.source_hold(Feeder::Window)? {
        None => None,
        Some(Hold::Paused) => Some(copy::source_line("window", true)),
        Some(Hold::Off) => Some(copy::source_line("window", false)),
    })
}

fn walker_cmd() -> Command {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("fatfish-walker")));
    match sibling.filter(|path| path.is_file()) {
        Some(path) => Command::new(path),
        None => Command::new("fatfish-walker"),
    }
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
    fn the_window_off_line_is_the_off_notice() {
        let off = copy::source_line("window", false);
        assert_eq!(
            off,
            "Window capture is off. Run fatfish source enable window."
        );
        assert!(off_notice(&off));
        assert!(!off_notice(&copy::source_line("window", true)));
        assert_eq!(
            copy::source_line("window", true),
            "Window capture is paused. Run fatfish source resume window."
        );
        for feeder in ["note", "git", "shell", "transcript", "codex", "cursor"] {
            assert!(!off_notice(&copy::source_line(feeder, false)));
            assert!(!off_notice(&copy::source_line(feeder, true)));
        }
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
}
