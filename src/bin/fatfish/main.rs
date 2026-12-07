//! `fatfish`, the agents CLI (BRA-186, BRA-187): init, ingest, feed-git, capture,
//! search, recent, show, context, status, forget and version over the engine. Std-only arguments.
//! Help screens are CLI copy v1.14 (BRA-248). Text on a terminal, JSON when piped or with `--json`.

mod copy;
#[cfg(target_os = "linux")]
mod desktop;
mod feed;
mod feed_git;
mod help;
mod onboard;
mod rows;
mod rpc;
mod status;

use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::time::Duration;

use fatfish_spikes::appshot;
use fatfish_spikes::engine::{
    AppshotStore, Ask, Brief, Consent, Engine, Error, Hit, Hold, Init, Line, Paths, Preview, Query,
    Reader, Reads, Reject, Selector, Status, Window,
};
use fatfish_spikes::journal::RUNTIME_TELEMETRY_OFF;
use fatfish_spikes::policy::clock::MonotonicClock;
use fatfish_spikes::policy::ids::Feeder;
use serde::Serialize;
use serde_json::json;
use time::{OffsetDateTime, UtcOffset};
use zeroize::Zeroizing;

const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_IMAGE_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// Options that take a value, and what the missing-value line suggests.
const VALUES: &[(&str, &str)] = &[
    ("--home", "DIR"),
    ("--wait", "5"),
    ("--limit", "10"),
    ("--since", "1d"),
    ("--feeder", "git"),
    ("--snippet-bytes", "240"),
    ("--text", "TEXT"),
    ("--ref", "REF"),
    ("--locator", "NAME"),
    ("--id", "ID"),
    ("--out", "PATH"),
    ("--budget", "800"),
    ("--install-model", "DIR"),
    ("--install-runtime", "FILE"),
    ("--idle-secs", "90"),
];

/// Every option each command takes, besides `--home`, `--wait`, `--json`
/// and `-h`.
fn options(command: &str) -> &'static [&'static str] {
    match command {
        "source" => &["--images"],
        "ingest" => &["--feeder", "--text", "--ref", "--locator"],
        "feed-git" => &["--chain", "--global"],
        "capture" => &["--dry-run", "--image"],
        "capture-window" => &["--dry-run", "--grab"],
        "search" => &["--limit", "--since", "--feeder", "--snippet-bytes"],
        "recent" => &[
            "--limit",
            "--since",
            "--feeder",
            "--snippet-bytes",
            "--moments",
        ],
        "show" => &["--id", "--image", "--out"],
        "forget" => &["--id", "--feeder", "--ref", "--all", "--yes", "--dry-run"],
        "context" => &["--budget", "--since", "--feeder"],
        "embed" => &[
            "--backfill",
            "--worker",
            "--idle-secs",
            "--install-model",
            "--install-runtime",
        ],
        _ => &[],
    }
}

/// Commands that are named but not shipped in this version.
const UNAVAILABLE: &[&str] = &["served"];

/// A command with no help and no "not available" line.
fn unknown(command: &str) -> bool {
    help::command(command).is_none() && !UNAVAILABLE.contains(&command)
}

fn unknown_line(command: &str) -> String {
    format!("Unknown command: {command}. See fatfish --help")
}

fn not_available_line(command: &str) -> String {
    format!("{command} is not available in this version. See fatfish --help")
}

enum Fail {
    /// A `usage` line, exit 64.
    Usage(String),
    Engine(Error),
    /// stdout could not be written.
    Stdout(std::io::Error),
}

impl From<Error> for Fail {
    fn from(error: Error) -> Self {
        Self::Engine(error)
    }
}

impl From<std::io::Error> for Fail {
    fn from(error: std::io::Error) -> Self {
        Self::Stdout(error)
    }
}

#[derive(Default)]
struct Args {
    command: String,
    words: Vec<String>,
    options: Vec<(String, Option<String>)>,
    home: Option<PathBuf>,
    wait: Option<String>,
    help: bool,
    json: bool,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Self, Fail> {
        let mut args = Self::default();
        let mut raw = raw.iter();
        while let Some(arg) = raw.next() {
            let mut value = || {
                let example = VALUES.iter().find(|(name, _)| name == arg).map(|v| v.1);
                raw.next().cloned().ok_or_else(|| {
                    Fail::Usage(format!(
                        "{arg} needs a value, for example {arg} {}",
                        example.unwrap_or("")
                    ))
                })
            };
            match arg.as_str() {
                "-h" | "--help" => args.help = true,
                // Read in main, so a parse error is JSON when asked too.
                "--json" => args.json = true,
                "--home" => args.home = Some(value()?.into()),
                "--wait" => args.wait = Some(value()?),
                // Aliases for `fatfish version`, so they print its one line.
                "-V" | "--version" if args.command.is_empty() => args.command = "version".into(),
                option if option.starts_with('-') && option.len() > 1 => {
                    if !options(&args.command).contains(&option) {
                        let command = args.command.as_str();
                        return Err(Fail::Usage(match command {
                            "" => format!("Unknown option: {option}. See fatfish --help"),
                            // An unknown command says so, flags or not.
                            _ if unknown(command) => unknown_line(command),
                            // pause/resume/served have no help page; don't point at one.
                            c if UNAVAILABLE.contains(&c) => not_available_line(command),
                            _ => format!(
                                "Unknown option for {command}: {option}. See fatfish {command} --help"
                            ),
                        }));
                    }
                    let takes = VALUES.iter().any(|(name, _)| name == arg);
                    let value = if takes { Some(value()?) } else { None };
                    args.options.push((option.to_owned(), value));
                }
                word if args.command.is_empty() => args.command = word.to_owned(),
                word => args.words.push(word.to_owned()),
            }
        }
        Ok(args)
    }

    fn all(&self, name: &str) -> Vec<&str> {
        let named = self.options.iter().filter(|(option, _)| option == name);
        named
            .map(|(_, value)| value.as_deref().unwrap_or(""))
            .collect()
    }

    fn one(&self, name: &str) -> Option<&str> {
        self.all(name).pop()
    }

    fn has(&self, name: &str) -> bool {
        !self.all(name).is_empty()
    }

    /// A number in `range`, else the option's out-of-range line.
    fn number(
        &self,
        name: &str,
        range: std::ops::RangeInclusive<u64>,
        line: &str,
    ) -> Result<Option<u64>, Fail> {
        let value = match name {
            "--wait" => self.wait.as_deref(),
            _ => self.one(name),
        };
        value
            .map(|v| {
                v.parse()
                    .ok()
                    .filter(|n| range.contains(n))
                    .ok_or_else(|| Fail::Usage(line.into()))
            })
            .transpose()
    }
}

struct Cli {
    args: Args,
    json: bool,
    paths: Option<Paths>,
}

fn main() -> ExitCode {
    // FAT-5: ONNX Runtime reads ORT_DISABLE_TELEMETRY when it starts, which is
    // later and on demand (ort's load-dynamic), possibly on another thread.
    // SAFETY: this is the first statement of main, so this process has one
    // thread: std starts none before main, nothing linked here starts one
    // from a static constructor, and ONNX Runtime is not loaded yet. No
    // other thread can read or write the environment while it is set.
    unsafe { std::env::set_var(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1) };
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let json = !std::io::stdout().is_terminal() || raw.iter().any(|a| a == "--json");
    if onboard::detect_command(&raw).is_some() {
        return ExitCode::from(onboard::dispatch(&raw, json));
    }
    let (args, parsed) = match Args::parse(&raw) {
        Ok(args) => (args, Ok(())),
        Err(fail) => (Args::default(), Err(fail)),
    };
    let mut cli = Cli {
        args,
        json,
        paths: None,
    };
    let result = parsed.and_then(|()| cli.run());
    ExitCode::from(result.unwrap_or_else(|fail| cli.fail(fail)))
}

/// The background `embed --backfill`. It sets ORT_DISABLE_TELEMETRY itself
/// too, so the child that loads ONNX Runtime has it from its first
/// instruction, whatever its own `main` does (FAT-5).
fn backfill_command(exe: &Path, home: Option<&Path>) -> Command {
    let mut child = Command::new(exe);
    child.args(["embed", "--backfill"]);
    if let Some(home) = home {
        child.arg("--home").arg(home);
    }
    child.env(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1);
    child
}

impl Cli {
    fn run(&mut self) -> Result<u8, Fail> {
        if self.args.command == "help" {
            // `fatfish help [command]`, like `fatfish [command] --help`.
            let topic = self.args.words.first().map_or("", String::as_str);
            let Some(text) = help::command(topic).or(topic.is_empty().then_some(help::TOP)) else {
                return Err(Fail::Usage(unknown_line(topic)));
            };
            say(text.trim_end())?;
            return Ok(0);
        }
        let command = self.args.command.clone();
        if self.args.help {
            say(help::command(&command).unwrap_or(help::TOP).trim_end())?;
            return Ok(0);
        }
        if command.is_empty() {
            eprintln!("{}", help::TOP.trim_end());
            return Err(Fail::Usage(String::new()));
        }
        if help::command(&command).is_none() {
            return Err(Fail::Usage(match command.as_str() {
                c if UNAVAILABLE.contains(&c) => not_available_line(&command),
                _ => unknown_line(&command),
            }));
        }
        // context always prints markdown, so it has no --json (CLI copy v1.14).
        if command == "context" && self.args.json {
            return Err(Fail::Usage(
                "Unknown option for context: --json. See fatfish context --help".into(),
            ));
        }
        if !matches!(
            command.as_str(),
            "search"
                | "context"
                | "source"
                | "feed-git"
                | "feed-shell"
                | "feed-transcripts"
                | "feed-codex"
                | "feed-cursor"
        ) && let Some(word) = self.args.words.first()
        {
            return Err(Fail::Usage(format!(
                "Unknown option for {command}: {word}. See fatfish {command} --help"
            )));
        }
        if command == "version" {
            return self.version();
        }
        let wait = self.args.number(
            "--wait",
            0..=60,
            "--wait must be 0 to 60, for example --wait 5",
        )?;
        let wait = Duration::from_secs(wait.unwrap_or(5));
        let query = self.query()?;
        let selector = (command == "forget").then(|| self.selector()).transpose()?;
        let terms = (command == "search").then(|| self.terms()).transpose()?;
        let brief = (command == "context")
            .then(|| self.brief(&query))
            .transpose()?;
        self.paths = Some(resolve(self.args.home.as_deref())?);
        if command == "feed-git" {
            let exit = self.feed_git(wait);
            self.embed_later();
            return exit;
        }
        if command == "feed-shell"
            || command == "feed-transcripts"
            || command == "feed-codex"
            || command == "feed-cursor"
        {
            let exit = match command.as_str() {
                "feed-shell" => self.feed_shell(wait),
                "feed-transcripts" => self.feed_transcripts(wait),
                "feed-codex" => self.feed_codex(wait),
                _ => self.feed_cursor(wait),
            };
            self.embed_later();
            return exit;
        }
        if command == "embed" {
            return self.embed(wait);
        }
        if command == "rpc" {
            return self.rpc(wait);
        }
        let paths = self.paths.as_ref().expect("resolved");
        let clock = Rc::new(MonotonicClock::default());
        if command == "init" {
            return self.init(Engine::init(paths, clock, wait));
        }
        if command == "forget" && self.args.has("--dry-run") {
            let selector = selector.expect("forget selector");
            return self.preview(&Engine::preview_forget(paths, clock, wait, &selector)?);
        }
        // Reads never write the journal (BRA-187); only ingest and forget open it to write.
        let reader = || Reader::open(paths, clock.clone(), wait);
        match command.as_str() {
            "ingest" => {
                let exit = self.ingest(&mut Engine::open(paths, clock, wait)?);
                self.embed_later();
                exit
            }
            "source" => {
                let (ask, feeder) = source_args(&self.args.words)?;
                if self.args.has("--images") {
                    if feeder != Feeder::Window || !matches!(ask, Ask::Enable | Ask::Disable) {
                        return Err(Fail::Usage(
                            "--images is only for source enable|disable window".into(),
                        ));
                    }
                    self.apply_window_images(
                        &mut Engine::open(paths, clock, wait)?,
                        ask == Ask::Enable,
                    )
                } else {
                    self.apply_source(&mut Engine::open(paths, clock, wait)?, feeder, ask)
                }
            }
            "capture" => {
                let exit = self.capture(|| Engine::open(paths, clock, wait));
                if !self.args.has("--dry-run") {
                    self.embed_later();
                }
                exit
            }
            "capture-window" => {
                let exit = self.capture_window(|| Engine::open(paths, clock.clone(), wait));
                if !self.args.has("--dry-run") {
                    self.embed_later();
                }
                exit
            }
            "search" => {
                let terms = terms.unwrap_or_default();
                let hits = reader()?
                    .search(&terms, &query)
                    .map_err(|e| self.since_usage(e))?;
                if hits.is_empty() {
                    // Stdout stays empty so a piped agent can read hits only.
                    let _ = writeln!(
                        std::io::stderr(),
                        "Nothing matched. Try fewer terms or a longer --since"
                    );
                }
                self.hits(&hits, "")?;
                // Grep convention: a miss is exit 1. Recent keeps exit 0.
                Ok(if hits.is_empty() { 1 } else { 0 })
            }
            "context" => {
                let (terms, brief) = brief.expect("context brief");
                let (brief, exit) = context(&reader()?, &terms, &brief, &local_offset)
                    .map_err(|e| self.since_usage(e))?;
                write_all_flushed(std::io::stdout().lock(), brief.as_bytes())?;
                Ok(exit)
            }
            "status" => {
                let health = reader()?.status()?;
                let hook = feed_git::global_hook_installed(paths);
                if self.json {
                    say(&status::json(&health, &local_offset, hook))?;
                } else {
                    let lime = color().then_some(match std::env::var("COLORTERM").as_deref() {
                        Ok("truecolor" | "24bit") => "\x1b[38;2;184;204;122m",
                        _ => "\x1b[38;5;150m",
                    });
                    for line in status::text(&health, &local_offset, lime) {
                        say(&line)?;
                    }
                    if hook {
                        for line in status::global_hook(&health) {
                            say(&line)?;
                        }
                    }
                }
                Ok(status::exit(&health))
            }
            "recent" => {
                let filtered = self.args.has("--since") || self.args.has("--feeder");
                let empty = match filtered {
                    true => "Nothing matched these filters. Loosen --since or --feeder",
                    false => "Nothing stored yet. See fatfish ingest --help",
                };
                if self.args.has("--moments") {
                    let moments = reader()?
                        .recent_moments(&query, OffsetDateTime::now_utc(), &local_offset)
                        .map_err(|e| self.since_usage(e))?;
                    self.moments(&moments, empty)
                } else {
                    let hits = reader()?.recent(&query).map_err(|e| self.since_usage(e))?;
                    self.hits(&hits, empty)
                }
            }
            "show" => {
                let ids = self.args.all("--id");
                if ids.is_empty() {
                    return Err(Fail::Usage(
                        "show needs --id. See fatfish show --help".into(),
                    ));
                }
                if self.args.has("--out") && !self.args.has("--image") {
                    return Err(Fail::Usage(
                        "--out needs --image. See fatfish show --help".into(),
                    ));
                }
                if self.args.has("--image") {
                    if ids.len() > 1 {
                        return Err(Fail::Usage(
                            "--image takes one --id. See fatfish show --help".into(),
                        ));
                    }
                    let id = ids[0];
                    let r = reader()?;
                    let mut hit = r.show(id)?;
                    let out = self.args.one("--out").map(Path::new);
                    let view = r.materialize_image(id, &paths.views, out)?;
                    if self.json {
                        emit(Ordered(&[
                            ("v", json!(1)),
                            ("id", json!(hit.id)),
                            ("feeder", json!(hit.feeder)),
                            ("ref", json!(hit.reference)),
                            ("locator", json!(hit.locator)),
                            ("at", json!(hit.at)),
                            ("text", json!(hit.snippet)),
                            ("image_path", json!(view.path)),
                            ("mime_type", json!(view.mime_type)),
                            ("width", json!(view.width)),
                            ("height", json!(view.height)),
                        ]))?;
                    } else {
                        let text = std::mem::take(&mut hit.snippet);
                        let now = OffsetDateTime::now_utc();
                        let head = rows::rows(std::slice::from_ref(&hit), now, &local_offset);
                        say(&format!(
                            "{}\nImage: {} ({} {}x{})\n\n{}",
                            head.concat(),
                            shown(&view.path, false),
                            view.mime_type,
                            view.width,
                            view.height,
                            rows::text(&text),
                        ))?;
                    }
                    return Ok(0);
                }
                let hits = if ids.len() == 1 {
                    vec![reader()?.show(ids[0])?]
                } else {
                    let hits = reader()?.show_many(&ids)?;
                    if hits.is_empty() {
                        return Err(Error::of("not_found").into());
                    }
                    hits
                };
                let now = OffsetDateTime::now_utc();
                for (index, mut hit) in hits.into_iter().enumerate() {
                    if self.json {
                        emit(Ordered(&[
                            ("v", json!(1)),
                            ("id", json!(hit.id)),
                            ("feeder", json!(hit.feeder)),
                            ("ref", json!(hit.reference)),
                            ("locator", json!(hit.locator)),
                            ("at", json!(hit.at)),
                            ("text", json!(hit.snippet)),
                        ]))?;
                    } else {
                        // recent's row without its snippet, a blank line, then the whole text.
                        let text = std::mem::take(&mut hit.snippet);
                        let head = rows::rows(std::slice::from_ref(&hit), now, &local_offset);
                        if index > 0 {
                            say("")?;
                        }
                        say(&format!("{}\n\n{}", head.concat(), rows::text(&text)))?;
                    }
                }
                Ok(0)
            }
            _ => {
                // The copy goes with a match, or with the open's expiry when nothing matched
                // (the dry run's "Would also delete the pre-upgrade copy"); say so either way.
                // The engine judges that under the writer lock, so it is this run's delete.
                let mut engine = Engine::open(paths, clock, wait)?;
                let forgot = engine.forget(&selector.expect("forget selector"))?;
                let (items, gaps) = (forgot.items, forgot.gaps);
                if self.json {
                    emit(Ordered(&[
                        ("v", json!(1)),
                        ("ok", json!(true)),
                        ("forgotten", json!(items)),
                        ("forgotten_gaps", json!(gaps)),
                    ]))?;
                } else {
                    say(&rows::forgot(items, gaps, forgot.copy_deleted))?;
                }
                Ok(0)
            }
        }
    }

    fn embed(&self, wait: Duration) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("resolved");
        let dest = fatfish_spikes::journal::model_dir(&paths.key);
        if let Some(source) = self.args.one("--install-runtime") {
            let runtime = fatfish_spikes::journal::runtime_dir(&paths.key);
            match fatfish_spikes::journal::install_runtime(&runtime, Path::new(source)) {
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
            return match fatfish_spikes::journal::install_model(&dest, Path::new(source)) {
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
                .unwrap_or(fatfish_spikes::journal::DEFAULT_IDLE_SECS);
            if !fatfish_spikes::journal::model_installed(&dest) {
                eprintln!("embedding model is not installed");
                return Ok(2);
            }
            if !fatfish_spikes::journal::embedding_runtime(&dest) {
                eprintln!("embedding runtime is not installed");
                return Ok(2);
            }
            // Keyless privilege separation: never open agents.key or journal.db.
            let base_dir = paths
                .key
                .parent()
                .ok_or(Fail::Engine(Error::of("internal")))?;
            if let Err(message) = fatfish_spikes::journal::run_embed_worker(base_dir, idle_secs) {
                if message == "embed_worker_already_running" {
                    return Ok(0);
                }
                eprintln!("{message}");
                return Ok(2);
            }
            return Ok(0);
        }
        if !fatfish_spikes::journal::model_installed(&dest) {
            eprintln!("embedding model is not installed; using bm25 only");
            return Ok(0);
        }
        if !fatfish_spikes::journal::embedding_runtime(&dest) {
            eprintln!("embedding runtime is not installed; using bm25 only");
            return Ok(0);
        }
        let clock = Rc::new(MonotonicClock::default());
        let stored = Engine::backfill(paths, clock, wait)?;
        say(&format!("Embedded {stored} items.\n"))?;
        Ok(0)
    }

    /// With a model and runtime installed, a detached `embed --backfill`
    /// encodes what was just stored, so the command returns without waiting.
    fn embed_later(&self) {
        let Some(paths) = &self.paths else {
            return;
        };
        let runtime = fatfish_spikes::journal::runtime_dir(&paths.key)
            .join(fatfish_spikes::journal::runtime_file());
        if !fatfish_spikes::journal::model_installed(&fatfish_spikes::journal::model_dir(
            &paths.key,
        )) || !runtime.is_file()
        {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let _ = backfill_command(&exe, self.args.home.as_deref())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
    }

    /// One line on stderr (two for a missing journal); the JSON error line on
    /// stdout when piped.
    fn fail(&self, fail: Fail) -> u8 {
        let (code, retryable, exit, feeder, mut lines) = match fail {
            Fail::Stdout(error) => return stdout_failed(error),
            Fail::Usage(line) => ("usage", false, 64, None, vec![line]),
            Fail::Engine(error) => {
                let code = error.code;
                // forget deletes nothing when the copy stays, so a person can retry it (George,
                // BRA-199); this code is not retryable anywhere else.
                let retryable = error.retryable()
                    || (self.args.command == "forget"
                        && code == "journal_pre_upgrade_copy_not_removed");
                let exit = u8::try_from(error.exit_code()).unwrap_or(2);
                let lines = match error.newer_format {
                    Some(line) => vec![line],
                    None if code == "source_disabled" || code == "source_paused" => {
                        vec![copy::source_line(
                            error.feeder.as_deref().unwrap_or("source"),
                            code == "source_paused",
                        )]
                    }
                    None => vec![copy::error(code).to_owned()],
                };
                (code, retryable, exit, error.feeder, lines)
            }
        };
        let init = self.args.command == "init";
        let key = self.paths.as_ref().map(|p| shown(&p.key, false));
        let journal = self.paths.as_ref().map(|p| shown(&p.journal, true));
        // `journal_missing_no_reset` covers a missing file and a symlink. The
        // symlink is visible here, so the TTY line can say which one it is.
        if code == "journal_missing"
            && self.paths.as_ref().is_some_and(|paths| {
                std::fs::symlink_metadata(paths.journal.join("journal.db"))
                    .is_ok_and(|meta| meta.file_type().is_symlink())
            })
        {
            lines[0] = copy::JOURNAL_SYMLINK.to_owned();
        }
        // `key_permissions_too_open` covers the key file and its folder; say which, with
        // the path and the fix, as OpenSSH does for its keys. Nothing is chmodded (FAT-1).
        let key_fix = match (code, self.paths.as_ref()) {
            ("key_permissions_too_open", Some(paths)) => {
                let (headline, fix) = key_fix(paths);
                if let Some(headline) = headline {
                    lines[0] = headline.to_owned();
                }
                Some(fix)
            }
            _ => None,
        };
        if init
            && matches!(
                code,
                "key_permissions_too_open" | "key_missing" | "journal_missing"
            )
        {
            lines[0] += ", nothing changed";
        }
        match code {
            "journal_missing" => lines.push(format!(
                "Expected the journal at {}",
                journal.unwrap_or_default()
            )),
            "key_permissions_too_open" => lines.extend(key_fix),
            "key_invalid" => lines.push(format!("Key file: {}", key.unwrap_or_default())),
            "key_missing" if init => lines.push("To start fresh: fatfish init --home DIR".into()),
            _ => {}
        }
        for line in lines.iter().filter(|l| !l.is_empty()) {
            eprintln!("{line}");
        }
        if self.json
            && let Err(error) = say(&error_json(code, retryable, feeder.as_deref()))
        {
            // The usage or engine exit is already decided. Stdout's 2 applies
            // only when this run would have exited 0.
            let from_stdout = stdout_failed(error);
            return if exit == 0 { from_stdout } else { exit };
        }
        exit
    }

    fn init(&self, result: Result<Init, Error>) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("init paths");
        match (result?, self.json) {
            (Init::AlreadyInitialized { recovered }, true) => emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("status", json!("already_initialized")),
                ("recovered", json!(recovered)),
            ]))?,
            // CLI copy v1.9.
            (Init::AlreadyInitialized { recovered: true }, false) => say("Journal recovered.")?,
            (Init::AlreadyInitialized { recovered: false }, false) => {
                say("Already set up on this machine, nothing changed.")?
            }
            (Init::Created, true) => emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("key_path", json!(paths.key)),
                ("journal_path", json!(journal_dir(&paths.journal))),
                ("capture_enabled", json!(false)),
            ]))?,
            (Init::Created, false) => say(&format!(
                "Key created\n  {}\nJournal created\n  {}\n\nfatfish\nStored on this machine, encrypted\n\
                 Capture is off until you connect a source\n\nEnable notes\n  \
                 fatfish source enable notes\nAdd a note\n  \
                 fatfish ingest --feeder note --text \"...\"",
                shown(&paths.key, false),
                shown(&paths.journal, true),
            ))?,
        }
        Ok(0)
    }

    fn ingest(&self, engine: &mut Engine) -> Result<u8, Fail> {
        let flags = ["--feeder", "--text", "--ref", "--locator"];
        let statuses = if flags.iter().any(|f| self.args.has(f)) {
            let (Some("note"), Some(text)) = (self.args.one("--feeder"), self.args.one("--text"))
            else {
                return Err(Fail::Usage(
                    "ingest flags need --feeder note and --text. See fatfish ingest --help".into(),
                ));
            };
            let text = Zeroizing::new(text.to_owned());
            vec![match Line::new(
                Feeder::Note,
                text,
                self.args.one("--ref"),
                self.args.one("--locator"),
            ) {
                Ok(line) => engine.store(&line)?,
                Err(reject) => Status::Rejected(reject),
            }]
        } else {
            terminal_stdin("ingest", "JSON lines")?;
            let mut input = Zeroizing::new(Vec::new());
            let read = std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut input);
            read.map_err(|_| Error::of("internal"))?;
            engine.ingest(&input)?
        };
        self.report(&statuses)
    }

    /// The window in front (X11 or Wayland), via `fatfish-walker`, then the same store as `capture`.
    fn capture_window(&self, open: impl Fn() -> Result<Engine, Error>) -> Result<u8, Fail> {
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
    fn capture(&self, open: impl FnOnce() -> Result<Engine, Error>) -> Result<u8, Fail> {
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
            say(&line)?;
            return Ok(0);
        }
        self.report(&[status])
    }

    fn report(&self, statuses: &[Status]) -> Result<u8, Fail> {
        let (mut stored, mut dups, mut rejected, mut gaps) = (0, 0, 0, 0);
        for (n, status) in statuses.iter().enumerate() {
            let line = n + 1;
            let (status, id, code, refusal) = match status {
                Status::Ok(id) => ("ok", Some(id.as_str()), None, None),
                // A dup whose first copy is still in flight has no id yet.
                Status::Dup(id) => ("dup", id.as_deref(), None, None),
                Status::Gap => ("gap", None, None, None),
                Status::Rejected(reject) => ("rejected", None, Some(reject), None),
                Status::Refused { feeder, hold } => {
                    let paused = matches!(hold, Hold::Paused);
                    ("rejected", None, None, Some((*feeder, paused)))
                }
            };
            match status {
                "ok" => stored += 1,
                "dup" => dups += 1,
                "gap" => gaps += 1,
                _ => rejected += 1,
            }
            if self.json {
                let mut fields = vec![
                    ("v", json!(1)),
                    ("line", json!(line)),
                    ("status", json!(status)),
                ];
                fields.extend(id.map(|id| ("id", json!(id))));
                fields.extend(code.map(|r| ("code", json!(r.code))));
                fields.extend(refusal.map(|(_, paused)| {
                    let code = if paused {
                        "source_paused"
                    } else {
                        "source_disabled"
                    };
                    ("code", json!(code))
                }));
                emit(Ordered(&fields))?;
            } else if let Some(reject) = code {
                eprintln!("Line {line} not stored: {}", copy::rejected(reject));
            } else if let Some((feeder, paused)) = refusal {
                let id = feeder.id();
                eprintln!("Line {line} not stored: {}", copy::source_line(id, paused));
            }
        }
        if !self.json {
            let plural = if dups == 1 { "duplicate" } else { "duplicates" };
            let mut line = format!("Stored {stored}, {dups} {plural}, {rejected} rejected");
            if gaps > 0 {
                let word = if gaps == 1 { "gap" } else { "gaps" };
                line.push_str(&format!(", {gaps} {word}"));
            }
            line.push('.');
            say(&line)?;
        }
        Ok(if rejected > 0 { 1 } else { 0 })
    }

    fn apply_window_images(&self, engine: &mut Engine, enable: bool) -> Result<u8, Fail> {
        let set = engine.set_window_images(enable)?;
        let state = match set.state {
            Consent::Enabled => "enabled",
            Consent::Paused => "paused",
            Consent::Off => "off",
        };
        if self.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("source", json!("window")),
                ("images", json!(enable)),
                ("state", json!(state)),
                ("capture_enabled", json!(set.capture_enabled)),
            ]))?;
        } else {
            let line = match (enable, set.changed) {
                (true, true) => "window images enabled",
                (true, false) => "window images are already enabled",
                (false, true) => "window images off",
                (false, false) => "window images are already off",
            };
            say(line)?;
        }
        Ok(0)
    }

    fn apply_source(&self, engine: &mut Engine, feeder: Feeder, ask: Ask) -> Result<u8, Fail> {
        let set = engine.set_source(feeder, ask)?;
        let name = status::cli_name(feeder);
        let state = match set.state {
            Consent::Enabled => "enabled",
            Consent::Paused => "paused",
            Consent::Off => "off",
        };
        if self.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("source", json!(name)),
                ("state", json!(state)),
                ("capture_enabled", json!(set.capture_enabled)),
            ]))?;
        } else {
            let line = match set.changed {
                true => format!("{name} {state}"),
                false => format!("{name} is already {state}"),
            };
            say(&line)?;
        }
        Ok(0)
    }

    fn hits(&self, hits: &[Hit], empty: &str) -> Result<u8, Fail> {
        if self.json {
            for hit in hits {
                emit(V1 { v: 1, body: hit })?;
            }
        } else if hits.is_empty() {
            if !empty.is_empty() {
                say(empty)?;
            }
        } else {
            for row in rows::rows(hits, OffsetDateTime::now_utc(), &local_offset) {
                say(&row)?;
            }
        }
        Ok(0)
    }

    fn moments(&self, moments: &[fatfish_spikes::engine::Moment], empty: &str) -> Result<u8, Fail> {
        if self.json {
            emit(Ordered(&[
                ("schema_version", json!(1)),
                ("moments", json!(moments)),
            ]))?;
        } else if moments.is_empty() {
            if !empty.is_empty() {
                say(empty)?;
            }
        } else {
            for line in rows::moments(moments) {
                say(&line)?;
            }
        }
        Ok(0)
    }

    /// `forget --dry-run`: what would go, deleting nothing.
    fn preview(&self, preview: &Preview) -> Result<u8, Fail> {
        if self.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("dry_run", json!(true)),
                ("would_forget", json!(preview.count)),
                ("would_forget_gaps", json!(preview.gaps)),
                ("first_at", json!(preview.first_at)),
                ("last_at", json!(preview.last_at)),
                ("pre_upgrade_copy", json!(preview.pre_upgrade_copy)),
            ]))?;
            return Ok(0);
        }
        for line in rows::preview(preview, &local_offset) {
            say(&line)?;
        }
        Ok(0)
    }

    fn version(&self) -> Result<u8, Fail> {
        let version = Engine::version()?;
        if self.json {
            let body = Okay {
                ok: true,
                body: &version,
            };
            emit(V1 { v: 1, body })?;
        } else {
            let sha = version.git_sha.get(..8).unwrap_or(version.git_sha);
            say(&format!("fatfish {} ({sha})", version.version))?;
        }
        Ok(0)
    }

    fn query(&self) -> Result<Query, Fail> {
        let defaults = Query::default();
        let limit = self.args.number(
            "--limit",
            1..=50,
            "--limit must be 1 to 50, for example --limit 10",
        )?;
        let snippet = self.args.number(
            "--snippet-bytes",
            40..=2000,
            "--snippet-bytes must be 40 to 2000, for example 240",
        )?;
        let feeders = if self.args.command == "forget" {
            Vec::new()
        } else {
            self.feeders()?
        };
        Ok(Query {
            limit: limit.map_or(defaults.limit, |n| n as usize),
            since: self.args.one("--since").map(str::to_owned),
            feeders,
            snippet_bytes: snippet.map_or(defaults.snippet_bytes, |n| n as usize),
        })
    }

    fn feeders(&self) -> Result<Vec<Feeder>, Fail> {
        let feeder = |name: &str| {
            Feeder::parse(name).ok_or_else(|| {
                Fail::Usage(
                    "--feeder must be git, note, window, shell, transcript or codex, \
                     for example --feeder git"
                        .into(),
                )
            })
        };
        self.args.all("--feeder").into_iter().map(feeder).collect()
    }

    fn selector(&self) -> Result<Selector, Fail> {
        let usage = |line: &str| Err(Fail::Usage(line.into()));
        let feeders = self.feeders()?;
        let ids = self.args.all("--id");
        let refs = self.args.all("--ref");
        if feeders.len() > 1 {
            return usage("forget takes one --feeder. Run it once per feeder");
        }
        if refs.len() > 1 {
            return usage("forget takes one --ref. Run it once per ref");
        }
        match (
            ids.as_slice(),
            feeders.as_slice(),
            refs.as_slice(),
            self.args.has("--all"),
        ) {
            ([], [], [], false) => {
                usage("forget needs --id, --feeder or --all. Nothing was forgotten")
            }
            ([], [], [], true) if !self.args.has("--yes") && !self.args.has("--dry-run") => {
                usage("forget --all needs --yes. Nothing was forgotten")
            }
            ([], [], [], true) => Ok(Selector::All),
            ([id], [], [], false) => Ok(Selector::Id((*id).to_owned())),
            ([], [feeder], [], false) => Ok(Selector::Feeder(*feeder)),
            ([], [], [reference], false) => Ok(Selector::Ref((*reference).to_owned())),
            _ => usage("forget takes one of --id, --feeder or --all. Nothing was forgotten"),
        }
    }

    /// Up to 8 terms and 512 bytes.
    fn terms(&self) -> Result<String, Fail> {
        let terms = self.args.words.join(" ");
        let count = terms.split_whitespace().count();
        if count == 0 {
            return Err(Fail::Usage(
                "search needs terms. See fatfish search --help".into(),
            ));
        }
        if count > 8 {
            return Err(Fail::Usage(format!(
                "Too many terms: {count} given, 8 at most. Use fewer words"
            )));
        }
        if terms.len() > 512 {
            return Err(Fail::Usage(
                "Terms are over 512 bytes. Use fewer or shorter words".into(),
            ));
        }
        if terms.contains(char::is_control) {
            return Err(Fail::Usage(
                "Terms have control characters. Use plain words".into(),
            ));
        }
        Ok(terms)
    }

    /// context's terms (none needs --since) and options. The budget is
    /// checked before the journal opens, as the engine checks it.
    fn brief(&self, query: &Query) -> Result<(String, Brief), Fail> {
        let terms = match self.args.words.join(" ").split_whitespace().count() {
            0 if !self.args.has("--since") => {
                return Err(Fail::Usage(
                    "context needs terms or --since. See fatfish context --help".into(),
                ));
            }
            0 => String::new(),
            _ => self.terms()?,
        };
        let budget = match self.args.one("--budget") {
            None => Brief::default().budget,
            Some(n) => n
                .parse()
                .ok()
                .filter(|n| (100..=4000).contains(n))
                .ok_or(Fail::Engine(Error::of("budget_invalid")))?,
        };
        let brief = Brief {
            budget,
            since: query.since.clone(),
            feeders: query.feeders.clone(),
        };
        Ok((terms, brief))
    }

    /// The engine's only `usage` left after the checks above is `--since`.
    fn since_usage(&self, error: Error) -> Fail {
        match error.code {
            "usage" => {
                Fail::Usage("--since takes 2h, 1d or an RFC3339 time, for example 1d".into())
            }
            _ => Fail::Engine(error),
        }
    }
}

/// `fatfish context`'s stdout and exit: the brief, with the gap sentence on line 2 while a
/// gap is open (exit 4).
/// Waiting on a terminal for stdin looks like a hang, so say what to pipe instead.
fn terminal_stdin(command: &str, reads: &str) -> Result<(), Fail> {
    match std::io::stdin().is_terminal() {
        true => Err(Fail::Usage(format!(
            "{command} reads {reads} on stdin. See fatfish {command} --help"
        ))),
        false => Ok(()),
    }
}

fn source_args(words: &[String]) -> Result<(Ask, Feeder), Fail> {
    let usage = "Usage: fatfish source enable|disable|pause|resume git|notes|window|shell|transcripts|codex|cursor";
    let [action, source] = words else {
        return Err(Fail::Usage(usage.into()));
    };
    let ask = match action.as_str() {
        "enable" => Ask::Enable,
        "disable" => Ask::Disable,
        "pause" => Ask::Pause,
        "resume" => Ask::Resume,
        other => {
            return Err(Fail::Usage(format!(
                "Unknown action: {other}. Use enable, disable, pause or resume"
            )));
        }
    };
    let Some(feeder) = Feeder::ALL
        .into_iter()
        .find(|feeder| status::cli_name(*feeder) == source)
    else {
        return Err(Fail::Usage(format!(
            "Unknown source: {source}. Use git, notes, window, shell, transcripts, codex or cursor"
        )));
    };
    Ok((ask, feeder))
}

fn context(
    reader: &Reader,
    terms: &str,
    brief: &Brief,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> Result<(String, u8), Error> {
    let gap = reader.open_gap()?;
    let mut out = reader.context(terms, brief)?;
    let exit = match &gap {
        Some((gap, generated_at)) => {
            out = status::after_header(&out, &status::gap_line(gap, generated_at, offset));
            4
        }
        None => 0,
    };
    Ok((out, exit))
}

/// A desktop shortcut has no terminal, so stdout never reaches anyone.
/// The notification is extra: it does not replace the line or the exit.
fn notice(summary: &str, body: &str) {
    if std::io::stdout().is_terminal() {
        return;
    }
    #[cfg(target_os = "linux")]
    desktop::notify(summary, body);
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

/// The walker's exit when nothing is in front.
const WALKER_NO_WINDOW: i32 = 2;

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

/// `--home DIR`, else `FATFISH_HOME`, else the XDG config and data homes.
fn resolve(home: Option<&Path>) -> Result<Paths, Fail> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(home) = home.map(Path::to_path_buf).or_else(|| env("FATFISH_HOME")) {
        return Ok(Paths::under(&home)?);
    }
    let xdg = |name, fallback| {
        let dir = env(name).filter(|p| p.is_absolute());
        dir.or_else(|| env("HOME").map(|home| home.join(fallback)))
            .ok_or(Fail::Engine(Error::of("internal")))
    };
    Ok(Paths {
        key: xdg("XDG_CONFIG_HOME", ".config")?.join("fatfish/agents.key"),
        journal: xdg("XDG_DATA_HOME", ".local/share")?.join("fatfish/agents"),
        views: xdg("XDG_CACHE_HOME", ".cache")?.join("fatfish/views"),
    })
}

fn journal_dir(path: &Path) -> String {
    format!("{}/", path.display())
}

/// A path for a person: `~` for the home directory, a journal with its `/`.
/// The headline to use instead of the key file's, when it is the folder that is refused,
/// and the fix line naming the path.
fn key_fix(paths: &Paths) -> (Option<&'static str>, String) {
    use std::os::unix::fs::MetadataExt;
    let file_open = std::fs::symlink_metadata(&paths.key).is_ok_and(|m| m.mode() & 0o077 != 0);
    let dir = paths.key.parent().unwrap_or(Path::new("/"));
    if file_open {
        return (
            None,
            format!("Fix it with: chmod 600 {}", shown(&paths.key, false)),
        );
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if std::fs::metadata(dir).is_ok_and(|m| m.uid() != euid) {
        return (
            Some(copy::KEY_DIR_NOT_YOURS),
            "Move your key and journal to a folder you own: fatfish init --home DIR".to_owned(),
        );
    }
    (
        Some(copy::KEY_DIR_OPEN),
        format!("Fix it with: chmod 700 {}", shown(dir, false)),
    )
}

fn shown(path: &Path, dir: bool) -> String {
    // The journal reports canonical paths (macOS /var -> /private/var); HOME may be a link.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let canonical = home.as_ref().and_then(|h| std::fs::canonicalize(h).ok());
    let short = [home, canonical]
        .into_iter()
        .flatten()
        .find_map(|h| path.strip_prefix(h).ok().map(|p| Path::new("~").join(p)));
    let path = short.as_deref().unwrap_or(path);
    if dir {
        journal_dir(path)
    } else {
        path.display().to_string()
    }
}

unsafe extern "C" {
    /// POSIX: loads the time zone; localtime_r need not do it itself.
    fn tzset();
}

/// The local UTC offset at a Unix time, by the system's time zone.
fn local_offset(unix: i64) -> UtcOffset {
    let t = unix as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: tzset only reads TZ and the zone files; localtime_r reads `t`
    // and writes only into `tm`, which outlives the call.
    let filled = unsafe {
        tzset();
        !libc::localtime_r(&t, tm.as_mut_ptr()).is_null()
    };
    let seconds = if filled {
        // SAFETY: a zeroed tm is valid, and localtime_r filled this one.
        unsafe { tm.assume_init() }.tm_gmtoff
    } else {
        0
    };
    i32::try_from(seconds)
        .ok()
        .and_then(|s| UtcOffset::from_whole_seconds(s).ok())
        .unwrap_or(UtcOffset::UTC)
}

/// Color is off when NO_COLOR is set and not empty, or TERM is dumb
/// (BRA-183 v1.4); status calls this only on a terminal.
fn color() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    !set("NO_COLOR") && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

/// JSON objects keep the field order the copy gives (serde_json's own maps
/// sort their keys): a list of fields, or `v` and `ok` ahead of a struct.
struct Ordered<'a>(&'a [(&'a str, serde_json::Value)]);

impl Serialize for Ordered<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct V1<T> {
    v: u8,
    #[serde(flatten)]
    body: T,
}

#[derive(Serialize)]
struct Okay<T> {
    ok: bool,
    #[serde(flatten)]
    body: T,
}

/// The v1 error line. `feeder`, last as in copy v1.8's example, names the feeder of
/// `journal_gap_feeder_unknown`; the TTY line leaves it out.
fn error_json(code: &str, retryable: bool, feeder: Option<&str>) -> String {
    let mut fields = vec![
        ("v", json!(1)),
        ("ok", json!(false)),
        ("code", json!(code)),
        ("retryable", json!(retryable)),
    ];
    fields.extend(feeder.map(|feeder| ("feeder", json!(feeder))));
    serde_json::to_string(&Ordered(&fields)).unwrap_or_default()
}

fn emit(value: impl Serialize) -> std::io::Result<()> {
    if let Ok(line) = serde_json::to_string(&value) {
        say(&line)?;
    }
    Ok(())
}

/// One line on stdout. The caller turns a write error into the process exit.
fn say(text: &str) -> std::io::Result<()> {
    writeln!(std::io::stdout().lock(), "{text}")
}

/// `write_all` can fill the stdout line buffer and return Ok. Flush so that
/// error reaches the caller; process exit drops the buffer and ignores it.
fn write_all_flushed(mut out: impl Write, bytes: &[u8]) -> std::io::Result<()> {
    out.write_all(bytes)?;
    out.flush()
}

/// `internal`'s exit. The CLI contract has no broken-pipe code. A broken pipe
/// stays quiet; any other write error uses that line. The stderr write is
/// ignored so a failed stderr does not panic the process off exit 2.
fn stdout_failed(error: std::io::Error) -> u8 {
    if error.kind() != std::io::ErrorKind::BrokenPipe {
        let _ = writeln!(std::io::stderr(), "{}", copy::error("internal"));
    }
    2
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// FAT-5: the background child that loads ONNX Runtime is started with
    /// ORT_DISABLE_TELEMETRY=1 in its own environment.
    #[test]
    fn the_backfill_child_turns_runtime_telemetry_off() {
        for home in [None, Some(std::path::Path::new("/tmp/fatfish-home"))] {
            let child = backfill_command(std::path::Path::new("/bin/fatfish"), home);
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
        use fatfish_spikes::policy::clock::ManualClock;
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
    fn an_unknown_feeder_is_named_in_json_only() {
        assert_eq!(
            error_json("journal_gap_feeder_unknown", false, Some("cron")),
            r#"{"v":1,"ok":false,"code":"journal_gap_feeder_unknown","retryable":false,"feeder":"cron"}"#
        );
        assert_eq!(
            error_json("journal_missing", false, None),
            r#"{"v":1,"ok":false,"code":"journal_missing","retryable":false}"#
        );
        assert!(!copy::error("journal_gap_feeder_unknown").contains("cron"));
    }

    /// Accepts the bytes, then fails the flush: a buffered stdout error.
    struct FlushFails;

    impl Write for FlushFails {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
    }

    #[test]
    fn a_buffered_stdout_failure_surfaces_on_flush() {
        let error = write_all_flushed(
            FlushFails,
            b"fatfish context for: deploy. Nothing captured yet.\n",
        );
        assert_eq!(error.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
    }

    /// context-with-gap.md from the engine on its fake clock at 09:40 (+02:00, as the status
    /// goldens), through `context()`, the function the context arm calls. It does not run the
    /// binary. Byte for byte against tests/fixtures and the ui/space copy, exit 4. The journal
    /// lives in a temp dir; HOME is never read.
    #[test]
    fn context_with_gap_matches_both_goldens() {
        use fatfish_spikes::policy::clock::ManualClock;
        let at = |rfc: &str| {
            let t = OffsetDateTime::parse(rfc, &time::format_description::well_known::Rfc3339);
            u64::try_from(t.unwrap().unix_timestamp_nanos()).unwrap()
        };
        let dir = std::env::temp_dir().join(format!("fatfish-cli-gap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::under(&dir).unwrap();
        let clock = Rc::new(ManualClock::new(at("2026-10-08T07:00:00Z")));
        assert!(matches!(
            Engine::init(&paths, clock.clone(), Duration::ZERO),
            Ok(Init::Created)
        ));
        let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
        engine.set_source(Feeder::Note, Ask::Enable).unwrap();
        engine.set_source(Feeder::Git, Ask::Enable).unwrap();
        let note = br#"{"v":1,"feeder":"note","text":"Release checklist: tag, notes, smoke test","ref":"release-checklist"}"#;
        assert!(matches!(engine.ingest(note).unwrap()[..], [Status::Ok(_)]));
        clock.advance(at("2026-10-08T07:40:00Z") - at("2026-10-08T07:00:00Z"));
        let gap = engine.ingest(br#"{"v":1,"feeder":"git","gap":true}"#);
        assert!(matches!(gap.unwrap()[..], [Status::Gap]));
        drop(engine);

        let raw = ["context", "release", "checklist", "--budget", "800"].map(String::from);
        let cli = Cli {
            args: Args::parse(&raw).ok().unwrap(),
            json: false,
            paths: None,
        };
        let (terms, brief) = cli.brief(&cli.query().ok().unwrap()).ok().unwrap();
        let reader = Reader::open(&paths, clock, Duration::ZERO).unwrap();
        let cest = |_| UtcOffset::from_hms(2, 0, 0).unwrap();
        let (out, exit) = context(&reader, &terms, &brief, &cest).unwrap();
        drop(reader);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            out,
            include_str!("../../../tests/fixtures/bra188/context-with-gap.md")
        );
        assert_eq!(
            out,
            include_str!("../../../ui/space/fixtures/context-with-gap.md")
        );
        assert_eq!(exit, 4);
    }

    /// A bare `write_all`, or `let _ = write_all_flushed(...)` with no `?`,
    /// fails. The status-arm marker keeps the slice off this test.
    #[test]
    fn context_call_site_flushes() {
        let src = include_str!("main.rs");
        let start = src
            .find("            \"context\" => {")
            .expect("context arm");
        let marker = "            \"status\" =>";
        let test_at = src.find("fn context_call_site_flushes").expect("this test");
        let prefix = &src[start..test_at];
        assert!(
            prefix.contains(marker),
            "status arm marker missing; the slice would include this test"
        );
        let arm = prefix.split(marker).next().unwrap();
        assert!(
            arm.contains("write_all_flushed(std::io::stdout().lock(), brief.as_bytes())?;"),
            "context must flush and propagate the error:\n{arm}"
        );
    }
}
