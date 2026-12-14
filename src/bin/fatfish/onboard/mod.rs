//! CLI handlers for `fatfish onboard` and `fatfish session`.

mod finish;
mod inspect;
mod session;

use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::Paths;
use fatfish::onboard::compact::DEFAULT_TARGET_FRAMES;
use fatfish::onboard::hot::{
    VIEW_TTL_SECS, onboard_root, sweep_expired_sessions, sweep_stale_views,
};
use fatfish::onboard::{now_wall_ms, validate_slug};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::help;

/// Checks if the raw CLI args invoke `onboard` or `session`, returning that command name.
pub fn detect_command(raw: &[String]) -> Option<&'static str> {
    let mut iter = raw.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--home" | "--wait" => {
                let _ = iter.next();
            }
            "--json" | "-h" | "--help" => {}
            s if s.starts_with('-') => {}
            "onboard" => return Some("onboard"),
            "session" => return Some("session"),
            _ => return None,
        }
    }
    None
}

pub(super) struct CmdFail {
    exit: u8,
    code: &'static str,
    message: String,
}

impl CmdFail {
    fn store(error: String) -> Self {
        // A busy or unreadable database is distinct from a draft that no longer exists.
        match error.as_str() {
            "sqlite_query_5" | "sqlite_query_6" | "capture_busy" => {
                Self::blocked("busy", "Walkthrough is busy. Try again.")
            }
            "private_dir_missing"
            | "private_file_missing"
            | "session_not_found"
            | "invalid_session_uuid" => Self::rejected("not_found", error),
            "not_waiting" => Self::rejected(
                "not_waiting",
                "This walkthrough has already started or ended",
            ),
            _ => Self::blocked("internal", error),
        }
    }

    pub(super) fn usage(msg: impl Into<String>) -> Self {
        Self {
            exit: 64,
            code: "usage",
            message: msg.into(),
        }
    }

    pub(super) fn rejected(code: &'static str, msg: impl Into<String>) -> Self {
        Self {
            exit: 1,
            code,
            message: msg.into(),
        }
    }

    pub(super) fn blocked(code: &'static str, msg: impl Into<String>) -> Self {
        Self {
            exit: 2,
            code,
            message: msg.into(),
        }
    }

    pub(super) fn from_engine(err: fatfish::engine::Error) -> Self {
        Self {
            exit: u8::try_from(err.exit_code()).unwrap_or(2),
            code: err.code,
            message: err
                .detail
                .unwrap_or_else(|| crate::copy::error(err.code).to_owned()),
        }
    }
}

pub(super) struct SubArgs {
    command: String,
    pub(super) subcommand: Option<String>,
    pub(super) positionals: Vec<String>,
    options: Vec<(String, Option<String>)>,
    home: Option<PathBuf>,
    wait_secs: u64,
    pub(super) json: bool,
    help: bool,
}

const VALUE_FLAGS: &[&str] = &[
    "--home",
    "--wait",
    "--slug",
    "--session-id",
    "--expect-sha256",
    "--answer-id",
    "--reply-to",
    "--section",
    "--mode",
    "--hold",
    "--repo",
    "--after-seq",
    "--role",
    "--scene",
    "--text",
    "--frame",
    "--keep-frames",
    "--duration",
    "--allow-apps",
    "--holdback-ms",
];

impl SubArgs {
    fn parse(raw: &[String], default_json: bool) -> Result<Self, CmdFail> {
        let mut out = Self {
            command: String::new(),
            subcommand: None,
            positionals: Vec::new(),
            options: Vec::new(),
            home: None,
            wait_secs: 5,
            json: default_json,
            help: false,
        };
        let mut iter = raw.iter();
        let mut end_of_options = false;
        while let Some(arg) = iter.next() {
            if !end_of_options && arg == "--" {
                end_of_options = true;
                continue;
            }
            if end_of_options {
                if out.command.is_empty() {
                    out.command = arg.clone();
                } else if out.subcommand.is_none() {
                    out.subcommand = Some(arg.clone());
                } else {
                    out.positionals.push(arg.clone());
                }
                continue;
            }
            match arg.as_str() {
                "-h" | "--help" => out.help = true,
                "--json" => out.json = true,
                "--home" => {
                    let v = iter.next().ok_or_else(|| {
                        CmdFail::usage("--home needs a value, for example --home DIR")
                    })?;
                    out.home = Some(PathBuf::from(v));
                }
                "--wait" => {
                    let v = iter.next().ok_or_else(|| {
                        CmdFail::usage("--wait needs a value, for example --wait 5")
                    })?;
                    let n: u64 =
                        v.parse()
                            .ok()
                            .filter(|n| (0..=60).contains(n))
                            .ok_or_else(|| {
                                CmdFail::usage("--wait must be 0 to 60, for example --wait 5")
                            })?;
                    out.wait_secs = n;
                }
                flag if flag.starts_with('-') && flag.len() > 1 => {
                    if VALUE_FLAGS.contains(&flag) {
                        let v = iter
                            .next()
                            .ok_or_else(|| CmdFail::usage(format!("{flag} needs a value")))?;
                        out.options.push((flag.to_owned(), Some(v.clone())));
                    } else if matches!(
                        flag,
                        "--crop"
                            | "--export"
                            | "--stdin"
                            | "--confirm"
                            | "--with-images"
                            | "--desktop"
                            | "--turns-only"
                            | "--if-waiting"
                            | "--remove"
                    ) {
                        out.options.push((flag.to_owned(), None));
                    } else {
                        return Err(CmdFail::usage(format!("Unknown option: {flag}")));
                    }
                }
                word if out.command.is_empty() => out.command = word.to_owned(),
                word if out.subcommand.is_none() => out.subcommand = Some(word.to_owned()),
                word => out.positionals.push(word.to_owned()),
            }
        }
        if out.has("--remove") && out.subcommand.as_deref() != Some("answer") {
            return Err(CmdFail::usage("--remove requires onboard answer"));
        }
        if out.has("--if-waiting") && out.subcommand.as_deref() != Some("stop") {
            return Err(CmdFail::usage("--if-waiting requires onboard stop"));
        }
        if matches!(out.subcommand.as_deref(), Some("review" | "resume"))
            && !out.positionals.is_empty()
        {
            if out.positionals.len() != 1 || out.has("--slug") || out.has("--session-id") {
                return Err(CmdFail::usage(
                    "Use one walkthrough link or --slug and --session-id",
                ));
            }
            let (slug, id) = fatfish::onboard::review::parse_link(&out.positionals[0])
                .map_err(CmdFail::usage)?;
            out.options.push(("--slug".into(), Some(slug.into())));
            out.options.push(("--session-id".into(), Some(id.into())));
        }
        Ok(out)
    }

    pub(super) fn one(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.options.iter().any(|(k, _)| k == name)
    }
}

pub fn dispatch(raw: &[String], default_json: bool) -> u8 {
    let parsed = match SubArgs::parse(raw, default_json) {
        Ok(p) => p,
        Err(fail) => return emit_fail(fail, default_json),
    };
    let json_out = parsed.json;
    match run(&parsed) {
        Ok(code) => code,
        Err(fail) => emit_fail(fail, json_out),
    }
}

fn emit_fail(fail: CmdFail, json_out: bool) -> u8 {
    if !fail.message.is_empty() {
        eprintln!("{}", fail.message);
    }
    if json_out {
        let line = json!({
            "v": 1,
            "ok": false,
            "code": fail.code,
            "retryable": fail.code == "busy",
            "error": fail.message,
        });
        let _ = writeln!(io::stdout().lock(), "{line}");
    }
    fail.exit
}

pub(super) fn emit_json(value: &Value) -> Result<(), CmdFail> {
    writeln!(io::stdout().lock(), "{value}")
        .map_err(|_| CmdFail::blocked("internal", "stdout write failed"))
}

pub(super) fn say(text: &str) -> Result<(), CmdFail> {
    writeln!(io::stdout().lock(), "{text}")
        .map_err(|_| CmdFail::blocked("internal", "stdout write failed"))
}

fn run(args: &SubArgs) -> Result<u8, CmdFail> {
    if args.help {
        let screen = help::command(&args.command).unwrap_or(help::TOP);
        say(screen.trim_end())?;
        return Ok(0);
    }
    let paths = resolve_paths(args.home.as_deref())?;
    if let Ok(root) = onboard_root(&paths) {
        let _ = sweep_stale_views(&root, VIEW_TTL_SECS);
    }
    let wait = Duration::from_secs(args.wait_secs);
    match args.command.as_str() {
        "session" => session::run_session(args, &paths),
        "onboard" => run_onboard(args, &paths, wait),
        _ => Err(CmdFail::usage(format!("Unknown command: {}", args.command))),
    }
}

fn resolve_paths(home: Option<&Path>) -> Result<Paths, CmdFail> {
    crate::resolve(home).map_err(|fail| match fail {
        crate::Fail::Engine(err) if err.code == "internal" => {
            CmdFail::blocked("internal", "could not resolve HOME")
        }
        crate::Fail::Engine(err) => CmdFail::from_engine(err),
        crate::Fail::Usage(msg) => CmdFail::usage(msg),
        crate::Fail::Stdout(_) => CmdFail::blocked("internal", "stdout write failed"),
    })
}

pub(super) fn require_slug(args: &SubArgs) -> Result<&str, CmdFail> {
    let slug = args
        .one("--slug")
        .ok_or_else(|| CmdFail::usage("Missing --slug <slug>"))?;
    validate_slug(slug)
        .map_err(|_| CmdFail::usage("Invalid --slug: use lowercase a-z, 0-9, -, _"))?;
    Ok(slug)
}

pub(super) fn require_human_tty(action: &str) -> Result<(), CmdFail> {
    if io::stdin().is_terminal() {
        Ok(())
    } else {
        Err(CmdFail::rejected(
            "tty_required",
            format!("{action} requires an interactive human TTY."),
        ))
    }
}

pub(super) fn require_human_confirm(
    action: &str,
    slug: &str,
    preview: &str,
) -> Result<(), CmdFail> {
    require_human_tty("Confirmation")?;
    let mut prompt_line = Zeroizing::new(String::new());
    let prompt = |out: &mut dyn Write| {
        write!(
            out,
            "{preview}Confirm {action} for onboard:{slug}? [yes/no]: "
        )
        .and_then(|_| out.flush())
        .map_err(|_| {
            CmdFail::rejected(
                "confirmation_aborted",
                "Could not display the confirmation.",
            )
        })
    };
    let read_res = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    {
        Ok(mut tty) => {
            prompt(&mut tty)?;
            BufReader::new(tty).read_line(&mut prompt_line)
        }
        Err(_) if io::stderr().is_terminal() => {
            prompt(&mut io::stderr().lock())?;
            BufReader::new(io::stdin().lock()).read_line(&mut prompt_line)
        }
        Err(_) => {
            return Err(CmdFail::rejected(
                "tty_required",
                "Confirmation needs a visible terminal.",
            ));
        }
    };
    if read_res.is_err() {
        return Err(CmdFail::rejected(
            "confirmation_aborted",
            "Confirmation could not be read from TTY.",
        ));
    }
    let answer = prompt_line.trim().to_ascii_lowercase();
    if matches!(answer.as_str(), "y" | "yes" | "confirm") {
        Ok(())
    } else {
        Err(CmdFail::rejected(
            "confirmation_declined",
            "Action cancelled (type 'yes' on an interactive TTY to confirm).",
        ))
    }
}

fn read_agents_key(paths: &Paths) -> Result<Zeroizing<[u8; 32]>, CmdFail> {
    fatfish::engine::read_key_bytes(paths).map_err(CmdFail::from_engine)
}

pub(super) fn parse_keep_frames(args: &SubArgs) -> Result<usize, CmdFail> {
    match args.one("--keep-frames") {
        None => Ok(DEFAULT_TARGET_FRAMES),
        Some(v) => v
            .parse::<usize>()
            .ok()
            .filter(|n| (8..=25).contains(n))
            .ok_or_else(|| CmdFail::usage("--keep-frames must be 8 to 25")),
    }
}

pub(super) fn parse_hold_24h(args: &SubArgs) -> Result<bool, CmdFail> {
    match args.one("--hold") {
        None => Ok(false),
        Some("24h") => Ok(true),
        Some(other) => Err(CmdFail::usage(format!(
            "Unsupported --hold value: {other}. Use --hold 24h"
        ))),
    }
}

/// Desktop operations are bound to an exact draft, even if a slug is reused.
fn open_store(
    args: &SubArgs,
    root: &Path,
    key: &[u8; 32],
    slug: &str,
    readonly: bool,
) -> Result<fatfish::onboard::hot::HotStore, CmdFail> {
    use fatfish::onboard::hot::HotStore;
    if let Some(id) = args.one("--session-id") {
        let store = HotStore::open(root, key, id, readonly).map_err(CmdFail::store)?;
        let meta = store.meta().map_err(CmdFail::store)?;
        if meta.slug != slug || meta.session_uuid != id || meta.expired_at(now_wall_ms()) {
            return Err(CmdFail::rejected(
                "not_found",
                "Walkthrough link does not match this draft",
            ));
        }
        Ok(store)
    } else {
        HotStore::find_by_slug(root, key, slug, readonly).map_err(CmdFail::store)
    }
}

fn run_onboard(args: &SubArgs, paths: &Paths, wait: Duration) -> Result<u8, CmdFail> {
    let sub = args.subcommand.as_deref().ok_or_else(|| {
        CmdFail::usage("Usage: fatfish onboard <subcommand>. See fatfish onboard --help")
    })?;
    if sub == "saved" {
        return inspect::saved(args);
    }
    if sub == "resume" {
        return inspect::resume(args);
    }
    let root = onboard_root(paths).map_err(|e| CmdFail::blocked("internal", e))?;
    let clock = Rc::new(MonotonicClock::default());

    // Show reads committed sessions from journal.db without needing hot.db.
    if sub == "show" {
        return inspect::show(args, paths, &root, clock, wait);
    }

    let key = read_agents_key(paths)?;
    // Bound UI reads check expiry in open_store. Do not open and decrypt every
    // other draft for each interview tick, answer or frame comparison.
    if args.one("--session-id").is_none()
        || !(matches!(sub, "preview" | "answer" | "review")
            || sub == "poll" && args.has("--turns-only"))
    {
        let _ = sweep_expired_sessions(&root, &key, now_wall_ms());
    }

    match sub {
        "start" => session::start(args, paths, &root, &key, clock, wait),
        "attach" => session::attach(args, &root, &key),
        "review" => inspect::review(args, &root, &key),
        "preview" => inspect::preview(args, &root, &key),
        "answer" => inspect::answer(args, &root, &key),
        "record" => session::record(args, &root, &key),
        "poll" => inspect::poll(args, &root, &key, paths, clock, wait),
        "say" => inspect::say_turn(args, &root, &key),
        "stop" => finish::stop(args, &root, &key),
        "scenes" => inspect::scenes(args, &root, &key),
        "scene" => inspect::scene(args, &root, &key),
        "frames" => inspect::frames(args, &root, &key),
        "frame" => inspect::frame(args, &root, &key),
        "transcript" => inspect::transcript(args, &root, &key),
        "note" => inspect::note(args, &root, &key),
        "notes" => inspect::notes(args, &root, &key),
        "brief" => finish::brief(args, &root, &key),
        "omit" => finish::omit(args, &root, &key),
        "pin" => finish::pin(args, &root, &key),
        "finish" => finish::finish(args, paths, &root, &key, clock, wait),
        "confirm" => finish::confirm(args, paths, &root, &key, clock, wait),
        "discard" => finish::discard(args, &root, &key),
        other => Err(CmdFail::usage(format!(
            "Unknown onboard subcommand: {other}. See fatfish onboard --help"
        ))),
    }
}
