//! `fatfish`, the agents CLI: init, ingest, feed-git, capture,
//! search, recent, show, context, status, forget and version over the engine. Std-only arguments.
//! Text on a terminal, JSON when piped or with `--json`.

mod capture;
mod copy;
#[cfg(target_os = "linux")]
mod desktop;
mod embed;
mod feed;
mod feed_git;
mod help;
mod image_note;
mod mcp;
mod media;
mod onboard;
mod rows;
mod rpc;
mod similar;
mod status;

use std::cell::Cell;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{
    Ask, Brief, Consent, DEFAULT_CONTEXT_MAX_IMAGES, Engine, Error, Hit, Hold, Init, Line,
    MAX_CONTEXT_IMAGES, Paths, Preview, Query, Reader, Reads, Selector, Status,
    sanitize_context_brief, sanitize_egress,
};
use fatfish::ids::Feeder;
use fatfish::journal::RUNTIME_TELEMETRY_OFF;
use serde::Serialize;
use serde_json::json;
use time::{OffsetDateTime, UtcOffset};
use zeroize::Zeroizing;

const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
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
    ("--budget-ms", "250"),
    ("--enable-adapter", "aider"),
    ("--disable-adapter", "aider"),
    ("--max-images", "3"),
    ("--max-distance", "0.22"),
];

/// Returns the missing-value example if `option` takes a value for `command`.
/// Handles per-command overrides (`ingest --image FILE` takes a value while
/// `capture --image` and `show --image` stay boolean).
fn value_example(command: &str, option: &str) -> Option<&'static str> {
    if command == "ingest" && option == "--image" {
        return Some("FILE");
    }
    VALUES
        .iter()
        .find(|(name, _)| *name == option)
        .map(|(_, example)| *example)
}

/// Every option each command takes, besides `--home`, `--wait`, `--json`
/// and `-h`.
fn options(command: &str) -> &'static [&'static str] {
    match command {
        "source" => &["--images"],
        "ingest" => &["--feeder", "--text", "--ref", "--locator", "--image"],
        "feed-git" => &["--chain", "--global", "--scan"],
        "feed-shell" | "feed-transcripts" | "feed-codex" | "feed-cursor" => &["--no-cache"],
        "feed-markdown" => &["--watch", "--unwatch", "--list", "--no-cache"],
        "feed-sync" => &[
            "--no-cache",
            "--budget-ms",
            "--enable-adapter",
            "--disable-adapter",
            "--list-adapters",
        ],
        "capture" => &["--dry-run", "--image"],
        "capture-window" => &["--dry-run", "--grab"],
        "search" => &[
            "--limit",
            "--since",
            "--feeder",
            "--snippet-bytes",
            "--has-image",
        ],
        "recent" => &[
            "--limit",
            "--since",
            "--feeder",
            "--snippet-bytes",
            "--moments",
            "--has-image",
        ],
        "show" => &["--id", "--image", "--out", "--sanitize"],
        "similar" => &["--id", "--limit", "--max-distance", "--since"],
        "forget" => &["--id", "--feeder", "--ref", "--all", "--yes", "--dry-run"],
        "context" => &[
            "--budget",
            "--since",
            "--feeder",
            "--with-images",
            "--max-images",
            "--has-image",
            "--sanitize",
        ],
        "embed" => &[
            "--backfill",
            "--worker",
            "--idle-secs",
            "--install-model",
            "--install-runtime",
        ],
        "mcp" => &["--print-config"],
        _ => &[],
    }
}

fn unknown(command: &str) -> bool {
    help::command(command).is_none()
}

fn unknown_line(command: &str) -> String {
    format!("Unknown command: {command}. See fatfish --help")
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

fn has_json_flag(raw: &[String]) -> bool {
    let mut command = "";
    let mut iter = raw.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--json" {
            return true;
        }
        if value_example(command, arg.as_str()).is_some() {
            let _ = iter.next();
            continue;
        }
        if command.is_empty() && !arg.starts_with('-') {
            command = arg.as_str();
        }
    }
    false
}

impl Args {
    fn parse(raw: &[String]) -> Result<Self, Fail> {
        let mut args = Self::default();
        let mut raw = raw.iter();
        let mut end_of_options = false;
        while let Some(arg) = raw.next() {
            if !end_of_options && arg == "--" {
                end_of_options = true;
                continue;
            }
            if end_of_options {
                if args.command.is_empty() {
                    args.command = arg.to_owned();
                } else {
                    args.words.push(arg.to_owned());
                }
                continue;
            }
            let unknown_opt = |option: &str, command: &str| {
                Fail::Usage(match command {
                    "" => format!("Unknown option: {option}. See fatfish --help"),
                    // An unknown command says so, flags or not.
                    _ if unknown(command) => unknown_line(command),
                    _ => format!(
                        "Unknown option for {command}: {option}. See fatfish {command} --help"
                    ),
                })
            };
            if let Some((flag, inline_val)) =
                arg.strip_prefix("--").and_then(|rest| rest.split_once('='))
            {
                let full_flag = format!("--{flag}");
                match full_flag.as_str() {
                    "--home" => args.home = Some(PathBuf::from(inline_val)),
                    "--wait" => args.wait = Some(inline_val.to_owned()),
                    option => {
                        if !options(&args.command).contains(&option)
                            || value_example(&args.command, option).is_none()
                        {
                            return Err(unknown_opt(arg, &args.command));
                        }
                        args.options
                            .push((option.to_owned(), Some(inline_val.to_owned())));
                    }
                }
                continue;
            }
            let command_snapshot = args.command.as_str();
            let mut value = || {
                let example = value_example(command_snapshot, arg.as_str());
                raw.next().cloned().ok_or_else(|| {
                    Fail::Usage(format!(
                        "{arg} needs a value, for example {arg} {}",
                        example.unwrap_or("")
                    ))
                })
            };
            match arg.as_str() {
                "-h" | "--help" => args.help = true,
                "--json" => args.json = true,
                "--home" => args.home = Some(value()?.into()),
                "--wait" => args.wait = Some(value()?),
                // Aliases for `fatfish version`, so they print its one line.
                "-V" | "--version" if args.command.is_empty() => args.command = "version".into(),
                option if option.starts_with('-') && option.len() > 1 => {
                    if !options(&args.command).contains(&option) {
                        return Err(unknown_opt(option, &args.command));
                    }
                    let takes = value_example(&args.command, option).is_some();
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
    stored: Cell<usize>,
}

fn main() -> ExitCode {
    // ONNX Runtime reads ORT_DISABLE_TELEMETRY when it starts, which is
    // later and on demand (ort's load-dynamic), possibly on another thread.
    // SAFETY: this is the first statement of main, so this process has one
    // thread: std starts none before main, nothing linked here starts one
    // from a static constructor, and ONNX Runtime is not loaded yet. No
    // other thread can read or write the environment while it is set.
    unsafe { std::env::set_var(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1) };
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let piped = !std::io::stdout().is_terminal();
    if onboard::detect_command(&raw).is_some() {
        return ExitCode::from(onboard::dispatch(&raw, piped || has_json_flag(&raw)));
    }
    let (args, parsed, json) = match Args::parse(&raw) {
        Ok(args) => {
            let json = piped || args.json;
            (args, Ok(()), json)
        }
        Err(fail) => (Args::default(), Err(fail), piped || has_json_flag(&raw)),
    };
    let mut cli = Cli {
        args,
        json,
        paths: None,
        stored: Cell::new(0),
    };
    let result = parsed.and_then(|()| cli.run());
    ExitCode::from(result.unwrap_or_else(|fail| cli.fail(fail)))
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
            if command.is_empty() {
                say(help::TOP.trim_end())?;
                return Ok(0);
            }
            let Some(text) = help::command(&command) else {
                return Err(Fail::Usage(unknown_line(&command)));
            };
            say(text.trim_end())?;
            return Ok(0);
        }
        if command.is_empty() {
            eprintln!("{}", help::TOP.trim_end());
            return Err(Fail::Usage(String::new()));
        }
        if help::command(&command).is_none() {
            return Err(Fail::Usage(unknown_line(&command)));
        }
        // context always prints markdown, so it has no --json.
        if command == "context" && self.args.json {
            return Err(Fail::Usage(
                "Unknown option for context: --json. See fatfish context --help".into(),
            ));
        }
        if !matches!(
            command.as_str(),
            "search"
                | "context"
                | "show"
                | "source"
                | "feed-git"
                | "feed-shell"
                | "feed-transcripts"
                | "feed-codex"
                | "feed-cursor"
                | "feed-markdown"
        ) && let Some(word) = self.args.words.first()
        {
            return Err(Fail::Usage(format!(
                "Unknown option for {command}: {word}. See fatfish {command} --help"
            )));
        }
        if command == "version" {
            return self.version();
        }
        if command == "mcp" && self.args.has("--print-config") {
            return self.mcp_print_config();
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
        let similar_req = (command == "similar")
            .then(|| self.similar_args(&query))
            .transpose()?;
        let resolved = resolve(self.args.home.as_deref())?;
        media::sweep_views_best_effort(&resolved.views);
        if let Ok(onboard_dir) = fatfish::onboard::hot::onboard_root(&resolved) {
            let _ = fatfish::onboard::views::sweep_stale_views(
                &onboard_dir,
                fatfish::onboard::views::VIEW_TTL_SECS,
            );
        }
        self.paths = Some(resolved);
        if command == "feed-git" {
            let exit = self.feed_git(wait);
            self.embed_if_stored();
            return exit;
        }
        if matches!(
            command.as_str(),
            "feed-shell"
                | "feed-transcripts"
                | "feed-codex"
                | "feed-cursor"
                | "feed-markdown"
                | "feed-sync"
        ) {
            let exit = match command.as_str() {
                "feed-shell" => self.feed_shell(wait),
                "feed-transcripts" => self.feed_transcripts(wait),
                "feed-codex" => self.feed_codex(wait),
                "feed-cursor" => self.feed_cursor(wait),
                "feed-markdown" => self.feed_markdown(wait),
                _ => self.feed_sync(wait),
            };
            self.embed_if_stored();
            return exit;
        }
        if command == "embed" {
            return self.embed(wait);
        }
        if command == "rpc" {
            return self.rpc(wait);
        }
        if command == "mcp" {
            return self.mcp(wait);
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
        // Reads never write the journal; only ingest and forget open it to write.
        let reader = || Reader::open(paths, clock.clone(), wait);
        match command.as_str() {
            "ingest" => {
                let exit = self.ingest(&mut Engine::open(paths, clock, wait)?);
                self.embed_if_stored();
                exit
            }
            "source" => {
                let (ask, target) = source_args(&self.args.words)?;
                let images = self.args.has("--images");
                if matches!(target, SourceTarget::All) && images && ask != Ask::Enable {
                    return Err(Fail::Usage(
                        "Use source disable all without --images".into(),
                    ));
                }
                if let SourceTarget::One(feeder) = target
                    && images
                {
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
                    self.apply_source(&mut Engine::open(paths, clock, wait)?, target, ask)
                }
            }
            "capture" => {
                let exit = self.capture(|| Engine::open(paths, clock, wait));
                if !self.args.has("--dry-run") {
                    self.embed_if_stored();
                }
                exit
            }
            "capture-window" => {
                let exit = self.capture_window(|| Engine::open(paths, clock.clone(), wait));
                if !self.args.has("--dry-run") {
                    self.embed_if_stored();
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
                let (mut brief, exit) = context(&reader()?, &terms, &brief, &local_offset)
                    .map_err(|e| self.since_usage(e))?;
                if self.args.has("--sanitize") {
                    brief = sanitize_context_brief(&brief).text;
                }
                write_all_flushed(std::io::stdout().lock(), brief.as_bytes())?;
                Ok(exit)
            }
            "status" => self.show_status(paths, &reader()?),
            "recent" => self.show_recent(&reader()?, &query),
            "show" => self.show_items(paths, &reader),
            "similar" => self.show_similar(&reader()?, similar_req.as_ref().expect("similar args")),
            _ => self.forget(paths, clock, wait, selector.expect("forget selector")),
        }
    }

    fn show_status(&self, paths: &Paths, reader: &Reader) -> Result<u8, Fail> {
        let health = reader.status()?;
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

    fn show_recent(&self, reader: &Reader, query: &Query) -> Result<u8, Fail> {
        let filtered =
            self.args.has("--since") || self.args.has("--feeder") || self.args.has("--has-image");
        let empty = match filtered {
            true => "Nothing matched these filters. Loosen --since or --feeder",
            false => "Nothing stored yet. See fatfish ingest --help",
        };
        if self.args.has("--moments") {
            let moments = reader
                .recent_moments(query, OffsetDateTime::now_utc(), &local_offset)
                .map_err(|e| self.since_usage(e))?;
            self.moments(&moments, empty)
        } else {
            let hits = reader.recent(query).map_err(|e| self.since_usage(e))?;
            self.hits(&hits, empty)
        }
    }

    fn show_items(
        &self,
        paths: &Paths,
        reader: &impl Fn() -> Result<Reader, Error>,
    ) -> Result<u8, Fail> {
        let mut owned_ids: Vec<String> = Vec::new();
        for raw in self
            .args
            .all("--id")
            .into_iter()
            .chain(self.args.words.iter().map(String::as_str))
        {
            for id in parse_item_targets(raw).map_err(Fail::Usage)? {
                if !owned_ids.contains(&id) {
                    owned_ids.push(id);
                }
            }
        }
        if owned_ids.is_empty() {
            return Err(Fail::Usage(
                "show needs --id or a fatfish:// link. See fatfish show --help".into(),
            ));
        }
        if self.args.has("--out") && !self.args.has("--image") {
            return Err(Fail::Usage(
                "--out needs --image. See fatfish show --help".into(),
            ));
        }
        let ids: Vec<&str> = owned_ids.iter().map(String::as_str).collect();
        if self.args.has("--image") {
            return media::show_images(self, &ids, paths, reader);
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
        let sanitize = self.args.has("--sanitize");
        for (index, mut hit) in hits.into_iter().enumerate() {
            if sanitize {
                hit.snippet = sanitize_egress(&hit.snippet).text;
            }
            if self.json {
                emit(show_item(&hit))?;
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

    fn forget(
        &self,
        paths: &Paths,
        clock: Rc<MonotonicClock>,
        wait: Duration,
        selector: Selector,
    ) -> Result<u8, Fail> {
        let mut engine = Engine::open(paths, clock, wait)?;
        let forgot = engine.forget(&selector)?;
        let (items, gaps) = (forgot.items, forgot.gaps);
        if self.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("forgotten", json!(items)),
                ("forgotten_gaps", json!(gaps)),
            ]))?;
        } else {
            say(&rows::forgot(items, gaps))?;
        }
        Ok(0)
    }

    /// One line on stderr (two for a missing journal); the JSON error line on
    /// stdout when piped.
    fn fail(&self, fail: Fail) -> u8 {
        let (code, retryable, exit, feeder, mut lines) = match fail {
            Fail::Stdout(error) => return stdout_failed(error),
            Fail::Usage(line) => ("usage", false, 64, None, vec![line]),
            Fail::Engine(error) => {
                let code = error.code;
                let retryable = error.retryable();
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
        // the path and the fix, as OpenSSH does for its keys. Nothing is chmodded.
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
        if self.args.one("--image").is_some() {
            return image_note::ingest_image(self, engine);
        }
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

    fn note_stored(&self, count: usize) {
        self.stored.set(self.stored.get() + count);
    }

    fn embed_if_stored(&self) {
        if self.stored.get() > 0 {
            self.embed_later();
        }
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
                    ("rejected", None, None, Some((*feeder, *hold)))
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
                fields.extend(refusal.map(|(_, hold)| ("code", json!(hold_code(hold)))));
                emit(Ordered(&fields))?;
            } else if let Some(reject) = code {
                eprintln!("Line {line} not stored: {}", copy::rejected(reject));
            } else if let Some((feeder, hold)) = refusal {
                let id = feeder.id();
                eprintln!(
                    "Line {line} not stored: {}",
                    copy::source_line(id, matches!(hold, Hold::Paused))
                );
            }
        }
        self.note_stored(stored);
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
        let state = consent_name(set.state);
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

    fn apply_source(
        &self,
        engine: &mut Engine,
        target: SourceTarget,
        ask: Ask,
    ) -> Result<u8, Fail> {
        let (name, set) = match target {
            SourceTarget::One(feeder) => (feeder.cli_name(), engine.set_source(feeder, ask)?),
            SourceTarget::All => (
                "all",
                engine.set_all_sources(
                    ask == Ask::Enable,
                    self.args.has("--images"),
                    &feed::sync::known_adapters(),
                )?,
            ),
        };
        let state = consent_name(set.state);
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

    fn moments(&self, moments: &[fatfish::engine::Moment], empty: &str) -> Result<u8, Fail> {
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
            images_only: self.args.has("--has-image"),
        })
    }

    fn feeders(&self) -> Result<Vec<Feeder>, Fail> {
        let feeder = |name: &str| {
            Feeder::parse(name).ok_or_else(|| {
                Fail::Usage(
                    "--feeder must be git, note, window, shell, transcript, codex or cursor, \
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
        let max_images_arg = self.args.number(
            "--max-images",
            1..=MAX_CONTEXT_IMAGES as u64,
            "--max-images must be 1 to 8, for example --max-images 3",
        )?;
        let max_images = match (self.args.has("--with-images"), max_images_arg) {
            (_, Some(n)) => n as usize,
            (true, None) => DEFAULT_CONTEXT_MAX_IMAGES,
            (false, None) => 0,
        };
        let brief = Brief {
            budget,
            since: query.since.clone(),
            feeders: query.feeders.clone(),
            max_images,
            images_only: query.images_only,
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

/// Parses a raw item ID or a `fatfish://item/<id>` / `fatfish://items/<id1>,<id2>` link into
/// one or more deduplicated item IDs.
pub(crate) fn parse_item_targets(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("item id or fatfish:// link cannot be empty".to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest_len) = lower.strip_prefix("fatfish://").map(str::len) {
        let rest = &trimmed[trimmed.len() - rest_len..];
        let path = rest
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        let path_lower = path.to_ascii_lowercase();
        let validate_id = |part: &str| -> Result<String, String> {
            let id = part.trim();
            if id.is_empty()
                || id.contains('/')
                || id.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(format!("invalid item id in fatfish link: {raw}"));
            }
            Ok(id.to_owned())
        };
        if let Some(id_len) = path_lower.strip_prefix("item/").map(str::len) {
            let id = &path[path.len() - id_len..];
            return Ok(vec![validate_id(id)?]);
        }
        if let Some(list_len) = path_lower.strip_prefix("items/").map(str::len) {
            let list = &path[path.len() - list_len..];
            let mut ids = Vec::new();
            for part in list.split(',') {
                let id = validate_id(part)?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return Err(format!("no item ids in fatfish link: {raw}"));
            }
            return Ok(ids);
        }
        return Err(
            "invalid fatfish link; use fatfish://item/<id> or fatfish://items/<id1>,<id2>"
                .to_owned(),
        );
    }
    Ok(vec![trimmed.to_owned()])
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

#[derive(Clone, Copy)]
enum SourceTarget {
    One(Feeder),
    All,
}

fn source_args(words: &[String]) -> Result<(Ask, SourceTarget), Fail> {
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
    if source == "all" {
        return match ask {
            Ask::Enable | Ask::Disable => Ok((ask, SourceTarget::All)),
            _ => Err(Fail::Usage(
                "Usage: fatfish source enable|disable all".into(),
            )),
        };
    }
    let Some(feeder) = Feeder::ALL
        .into_iter()
        .find(|feeder| feeder.cli_name() == source)
    else {
        return Err(Fail::Usage(format!(
            "Unknown source: {source}. Use git, notes, window, shell, transcripts, codex or cursor"
        )));
    };
    Ok((ask, SourceTarget::One(feeder)))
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

/// Color is off when NO_COLOR is set and not empty, or TERM is dumb;
/// status calls this only on a terminal.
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
struct ShowItem<'a> {
    v: u8,
    id: &'a str,
    feeder: Feeder,
    #[serde(rename = "ref")]
    reference: Option<&'a str>,
    locator: Option<&'a str>,
    at: &'a str,
    text: &'a str,
}

fn show_item(hit: &Hit) -> ShowItem<'_> {
    ShowItem {
        v: 1,
        id: &hit.id,
        feeder: hit.feeder,
        reference: hit.reference.as_deref(),
        locator: hit.locator.as_deref(),
        at: &hit.at,
        text: &hit.snippet,
    }
}

fn consent_name(state: Consent) -> &'static str {
    match state {
        Consent::Enabled => "enabled",
        Consent::Paused => "paused",
        Consent::Off => "off",
    }
}

fn hold_code(hold: Hold) -> &'static str {
    match hold {
        Hold::Paused => "source_paused",
        Hold::Off => "source_disabled",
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

/// The v1 error line. `feeder` (last) names the feeder of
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
    /// binary. Byte for byte against tests/fixtures, exit 4. The journal
    /// lives in a temp dir; HOME is never read.
    #[test]
    fn context_with_gap_matches_golden() {
        use fatfish::clock::ManualClock;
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
            stored: Cell::new(0),
        };
        let (terms, brief) = cli.brief(&cli.query().ok().unwrap()).ok().unwrap();
        let reader = Reader::open(&paths, clock, Duration::ZERO).unwrap();
        let cest = |_| UtcOffset::from_hms(2, 0, 0).unwrap();
        let (out, exit) = context(&reader, &terms, &brief, &cest).unwrap();
        drop(reader);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            out,
            include_str!("../../../tests/fixtures/golden/context-with-gap.md")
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

    #[test]
    fn arg_parser_supports_double_dash_inline_values_json_post_parse_and_bogus_help() {
        let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

        // `--` ends option parsing so hyphen-prefixed search terms work.
        let search = Args::parse(&to_vec(&["search", "--", "-Wall", "--limit"]))
            .ok()
            .unwrap();
        assert_eq!(search.command, "search");
        assert_eq!(search.words, vec!["-Wall", "--limit"]);
        assert!(!search.json);

        // `--flag=value` works for global and command options.
        let recent = Args::parse(&to_vec(&[
            "recent",
            "--limit=5",
            "--wait=3",
            "--home=/tmp/x",
        ]))
        .ok()
        .unwrap();
        assert_eq!(recent.one("--limit"), Some("5"));
        assert_eq!(recent.wait.as_deref(), Some("3"));
        assert_eq!(recent.home.as_deref(), Some(Path::new("/tmp/x")));

        // Boolean flag given `=value` is rejected cleanly.
        assert!(Args::parse(&to_vec(&["recent", "--moments=true"])).is_err());

        // `--text --json` treats `--json` as the value of `--text`, not as the JSON output flag.
        let raw_text_json = to_vec(&["ingest", "--feeder", "note", "--text", "--json"]);
        let ingest = Args::parse(&raw_text_json).ok().unwrap();
        assert_eq!(ingest.one("--text"), Some("--json"));
        assert!(!ingest.json);
        assert!(!has_json_flag(&raw_text_json));

        // Passing a second `--json` after `--text --json` enables JSON output cleanly.
        let raw_both = to_vec(&["ingest", "--feeder", "note", "--text", "--json", "--json"]);
        let ingest_both = Args::parse(&raw_both).ok().unwrap();
        assert_eq!(ingest_both.one("--text"), Some("--json"));
        assert!(ingest_both.json);
        assert!(has_json_flag(&raw_both));

        // `bogus --help` returns usage error (exit 64), matching `help bogus`.
        let mut bogus_cli = Cli {
            args: Args::parse(&to_vec(&["bogus", "--help"])).ok().unwrap(),
            json: false,
            paths: None,
            stored: Cell::new(0),
        };
        match bogus_cli.run() {
            Err(Fail::Usage(msg)) => assert_eq!(msg, unknown_line("bogus")),
            _ => panic!("bogus --help must fail with Fail::Usage"),
        }
    }
}
