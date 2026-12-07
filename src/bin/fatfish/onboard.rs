//! CLI handlers for `fatfish onboard` and `fatfish session`.

use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use fatfish_spikes::engine::{Brief, Engine, Paths, Reader, Reads};
use fatfish_spikes::onboard::compact::{
    CommitOptions, DEFAULT_SOFT_BYTE_BUDGET, DEFAULT_TARGET_FRAMES, MAX_BRIEF_BYTES,
    commit_to_journal, select_keyframes_celf, show_committed_session, validate_task_brief_v1,
};
use fatfish_spikes::onboard::detector::DEFAULT_HOLDBACK_MS;
use fatfish_spikes::onboard::hot::{
    HOLD_24H_MS, HotMeta, HotStore, export_view_png, onboard_root, shred_hot_session,
    sweep_expired_sessions,
};
use fatfish_spikes::onboard::ipc::{bind_turn_listener, send_turn, serve_turns};
use fatfish_spikes::onboard::record::PipeRecorder;
use fatfish_spikes::onboard::segment::{group_utterances, segment_and_align};
use fatfish_spikes::onboard::session::{
    DEFAULT_SESSION_DURATION_SECS, parse_duration_secs, start_session, status_session, stop_session,
};
use fatfish_spikes::onboard::{contains_secret_anywhere, now_wall_ms, slugify, validate_slug};
use fatfish_spikes::policy::clock::MonotonicClock;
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

struct CmdFail {
    exit: u8,
    code: &'static str,
    message: String,
}

impl CmdFail {
    fn usage(msg: impl Into<String>) -> Self {
        Self {
            exit: 64,
            code: "usage",
            message: msg.into(),
        }
    }

    fn rejected(code: &'static str, msg: impl Into<String>) -> Self {
        Self {
            exit: 1,
            code,
            message: msg.into(),
        }
    }

    fn blocked(code: &'static str, msg: impl Into<String>) -> Self {
        Self {
            exit: 2,
            code,
            message: msg.into(),
        }
    }

    fn from_engine(err: fatfish_spikes::engine::Error) -> Self {
        Self {
            exit: u8::try_from(err.exit_code()).unwrap_or(2),
            code: err.code,
            message: err
                .detail
                .unwrap_or_else(|| crate::copy::error(err.code).to_owned()),
        }
    }
}

struct SubArgs {
    command: String,
    subcommand: Option<String>,
    positionals: Vec<String>,
    options: Vec<(String, Option<String>)>,
    home: Option<PathBuf>,
    wait_secs: u64,
    json: bool,
    help: bool,
}

const VALUE_FLAGS: &[&str] = &[
    "--home",
    "--wait",
    "--slug",
    "--mode",
    "--hold",
    "--repo",
    "--after-seq",
    "--role",
    "--scene",
    "--text",
    "--frame",
    "--keep-frames",
    "--send",
    "--timeout",
    "--max-turns",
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
                            | "--listen"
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
        Ok(out)
    }

    fn one(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    fn has(&self, name: &str) -> bool {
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
            "error": fail.message,
        });
        let _ = writeln!(io::stdout().lock(), "{line}");
    }
    fail.exit
}

fn emit_json(value: &Value) -> Result<(), CmdFail> {
    writeln!(io::stdout().lock(), "{value}")
        .map_err(|_| CmdFail::blocked("internal", "stdout write failed"))
}

fn say(text: &str) -> Result<(), CmdFail> {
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
    let wait = Duration::from_secs(args.wait_secs);
    match args.command.as_str() {
        "session" => run_session(args, &paths),
        "onboard" => run_onboard(args, &paths, wait),
        _ => Err(CmdFail::usage(format!("Unknown command: {}", args.command))),
    }
}

fn resolve_paths(home: Option<&Path>) -> Result<Paths, CmdFail> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(home) = home.map(Path::to_path_buf).or_else(|| env("FATFISH_HOME")) {
        return Paths::under(&home).map_err(CmdFail::from_engine);
    }
    let xdg = |name, fallback| {
        let dir = env(name).filter(|p| p.is_absolute());
        dir.or_else(|| env("HOME").map(|home| home.join(fallback)))
            .ok_or_else(|| CmdFail::blocked("internal", "could not resolve HOME"))
    };
    Ok(Paths {
        key: xdg("XDG_CONFIG_HOME", ".config")?.join("fatfish/agents.key"),
        journal: xdg("XDG_DATA_HOME", ".local/share")?.join("fatfish/agents"),
        views: xdg("XDG_CACHE_HOME", ".cache")?.join("fatfish/views"),
    })
}

fn run_session(args: &SubArgs, paths: &Paths) -> Result<u8, CmdFail> {
    let root = onboard_root(paths).map_err(|e| CmdFail::blocked("internal", e))?;
    let sub = args
        .subcommand
        .as_deref()
        .ok_or_else(|| CmdFail::usage("Usage: fatfish session start|stop|status"))?;
    match sub {
        "start" => {
            require_human_tty("Starting a capture session")?;
            let duration_secs = match args.one("--duration") {
                Some(spec) => parse_duration_secs(spec)
                    .map_err(|e| CmdFail::usage(format!("Invalid --duration ({e}); max is 2h")))?,
                None => DEFAULT_SESSION_DURATION_SECS,
            };
            let allow_apps: Vec<String> = args
                .one("--allow-apps")
                .map(|s| s.split(',').map(|a| a.trim().to_owned()).collect())
                .unwrap_or_default();
            let state = start_session(&root, duration_secs, allow_apps, None)
                .map_err(|e| CmdFail::rejected("session_error", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "session_id": state.session_id,
                    "active": state.active,
                    "duration_secs": state.duration_secs,
                    "expires_at_ms": state.expires_at_ms,
                    "allow_apps": state.allow_apps,
                }))?;
            } else {
                say(&format!(
                    "Session started ({}, {}m cap).",
                    &state.session_id[..8],
                    state.duration_secs / 60
                ))?;
            }
            Ok(0)
        }
        "stop" => {
            let stopped = stop_session(&root, None).map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "stopped": stopped.is_some(),
                    "session_id": stopped.as_ref().map(|s| s.session_id.as_str()),
                }))?;
            } else if stopped.is_some() {
                say("Session stopped.")?;
            } else {
                say("No active session.")?;
            }
            Ok(0)
        }
        "status" => {
            let st = status_session(&root, None).map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "active": st.active,
                    "paused": st.paused,
                    "expired": st.expired,
                    "session_id": st.session_id,
                    "duration_secs": st.duration_secs,
                    "remaining_secs": st.remaining_secs,
                    "allow_apps": st.allow_apps,
                    "auto_paused_reason": st.auto_paused_reason,
                }))?;
            } else if st.active {
                say(&format!(
                    "Session active ({}s remaining, paused: {}, apps: {}).",
                    st.remaining_secs,
                    st.paused,
                    if st.allow_apps.is_empty() {
                        "all".to_owned()
                    } else {
                        st.allow_apps.join(", ")
                    }
                ))?;
            } else {
                say(if st.expired {
                    "Session expired (inactive)."
                } else {
                    "No active session."
                })?;
            }
            Ok(0)
        }
        other => Err(CmdFail::usage(format!(
            "Unknown session subcommand: {other}. Use start, stop, or status"
        ))),
    }
}

fn require_slug(args: &SubArgs) -> Result<&str, CmdFail> {
    let slug = args
        .one("--slug")
        .ok_or_else(|| CmdFail::usage("Missing --slug <slug>"))?;
    validate_slug(slug)
        .map_err(|_| CmdFail::usage("Invalid --slug: use lowercase a-z, 0-9, -, _"))?;
    Ok(slug)
}

fn require_human_tty(action: &str) -> Result<(), CmdFail> {
    if io::stdin().is_terminal() {
        Ok(())
    } else {
        Err(CmdFail::rejected(
            "tty_required",
            format!("{action} requires an interactive human TTY."),
        ))
    }
}

fn require_human_confirm(action: &str, slug: &str) -> Result<(), CmdFail> {
    require_human_tty("Confirmation")?;
    let mut prompt_line = Zeroizing::new(String::new());
    let read_res = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    {
        Ok(mut tty) => {
            let _ = write!(tty, "Confirm {action} for onboard:{slug}? [yes/no]: ");
            let _ = tty.flush();
            BufReader::new(tty).read_line(&mut prompt_line)
        }
        Err(_) => {
            let _ = write!(
                io::stderr().lock(),
                "Confirm {action} for onboard:{slug}? [yes/no]: "
            );
            let _ = io::stderr().lock().flush();
            BufReader::new(io::stdin().lock()).read_line(&mut prompt_line)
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
    fatfish_spikes::engine::read_key_bytes(paths).map_err(CmdFail::from_engine)
}

fn run_onboard(args: &SubArgs, paths: &Paths, wait: Duration) -> Result<u8, CmdFail> {
    let sub = args.subcommand.as_deref().ok_or_else(|| {
        CmdFail::usage("Usage: fatfish onboard <subcommand>. See fatfish onboard --help")
    })?;
    let root = onboard_root(paths).map_err(|e| CmdFail::blocked("internal", e))?;
    let clock = Rc::new(MonotonicClock::default());

    // `show` reads committed sessions from journal.db without needing hot.db.
    if sub == "show" {
        let slug = args
            .one("--slug")
            .or_else(|| args.positionals.first().map(String::as_str))
            .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard show <slug> [--with-images]"))?;
        let reader = Reader::open(paths, clock, wait).map_err(CmdFail::from_engine)?;
        let view = show_committed_session(reader.journal(), &root, slug, args.has("--with-images"))
            .map_err(|e| CmdFail::rejected("not_found", e))?;
        if args.json {
            emit_json(&json!({ "v": 1, "ok": true, "session": view }))?;
        } else {
            say(&format!(
                "Session {} ({}) [{}]",
                view.slug, view.status, view.mode
            ))?;
            if let Some(ref md) = view.brief_markdown {
                say("")?;
                say(md)?;
            }
            if !view.anchors.is_empty() {
                say("")?;
                say(&format!("Anchors: {}", view.anchors.join(", ")))?;
            }
            if !view.exported_images.is_empty() {
                say("")?;
                for img in &view.exported_images {
                    match &img.path {
                        Some(p) => say(&format!(
                            "  f-{:04} ({}x{}, {}) {}",
                            img.seq, img.width, img.height, img.relation, p
                        ))?,
                        None => say(&format!(
                            "  f-{:04} ({}x{}, {}) {}",
                            img.seq, img.width, img.height, img.relation, img.caption
                        ))?,
                    }
                }
            }
        }
        return Ok(0);
    }

    let key = read_agents_key(paths)?;
    let _ = sweep_expired_sessions(&root, &key, now_wall_ms());

    match sub {
        "start" => {
            let mode = args.one("--mode").unwrap_or("walkthrough");
            if !matches!(mode, "walkthrough" | "interview") {
                return Err(CmdFail::usage("--mode must be walkthrough or interview"));
            }
            let hold_24h = match args.one("--hold") {
                None => false,
                Some("24h") => true,
                Some(other) => {
                    return Err(CmdFail::usage(format!(
                        "Unsupported --hold value: {other}. Use --hold 24h"
                    )));
                }
            };
            let repo_path = args
                .one("--repo")
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let repo_root = std::fs::canonicalize(&repo_path)
                .unwrap_or(repo_path)
                .display()
                .to_string();

            let git_info = collect_local_git_context(&repo_root);
            let recent_context = Reader::open(paths, clock, wait)
                .ok()
                .and_then(|r| {
                    r.context(
                        "",
                        &Brief {
                            budget: 400,
                            since: Some("2h".to_owned()),
                            feeders: Vec::new(),
                        },
                    )
                    .ok()
                })
                .unwrap_or_default();

            let now = now_wall_ms();
            let uuid = random_uuid_cli()?;
            let slug = match args.one("--slug") {
                Some(s) => {
                    validate_slug(s).map_err(|_| {
                        CmdFail::usage("Invalid --slug: use lowercase a-z, 0-9, -, _")
                    })?;
                    s.to_owned()
                }
                None => {
                    let base = git_info
                        .branch
                        .as_deref()
                        .filter(|b| !b.is_empty() && *b != "HEAD")
                        .or_else(|| Path::new(&repo_root).file_name().and_then(|n| n.to_str()))
                        .unwrap_or("session");
                    format!("{}-{}", slugify(base), &uuid[..6])
                }
            };

            let safe_repo_name = if contains_secret_anywhere(&[&git_info.repo_name]) {
                "redacted".to_owned()
            } else {
                git_info.repo_name.clone()
            };
            let safe_branch = git_info
                .branch
                .clone()
                .filter(|b| !contains_secret_anywhere(&[b]));
            let safe_dirty: Vec<String> = git_info
                .dirty_files
                .iter()
                .filter(|f| !contains_secret_anywhere(&[f]))
                .cloned()
                .collect();
            let safe_commits: Vec<String> = git_info
                .recent_commits
                .iter()
                .filter(|c| !contains_secret_anywhere(&[c]))
                .cloned()
                .collect();
            let safe_context_lines: Vec<&str> = recent_context
                .lines()
                .filter(|l| !contains_secret_anywhere(&[l]))
                .take(6)
                .collect();
            let safe_repo_root = if contains_secret_anywhere(&[&repo_root]) {
                String::new()
            } else {
                repo_root.clone()
            };

            let guess_summary = format!(
                "Repo: {}, branch: {}, dirty files: {}, recent commits: {}",
                safe_repo_name,
                safe_branch.as_deref().unwrap_or("none"),
                safe_dirty.len(),
                safe_commits.len()
            );
            let initial_guess = json!({
                "repo": safe_repo_name,
                "branch": safe_branch,
                "dirty_files": safe_dirty,
                "recent_commits": safe_commits,
                "recent_context_2h": safe_context_lines,
                "guess": guess_summary,
            });
            let meta = HotMeta {
                session_uuid: uuid.clone(),
                slug: slug.clone(),
                mode: mode.to_owned(),
                status: "waiting_for_person".to_owned(),
                created_at_ms: now,
                hold_until_ms: hold_24h.then_some(now.saturating_add(HOLD_24H_MS)),
                repo_root: safe_repo_root,
                initial_guess_json: initial_guess.to_string(),
                draft_brief_md: String::new(),
                stopped_at_ms: None,
            };
            let _store = HotStore::create(&root, &key, &meta)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "session_uuid": uuid,
                    "slug": slug,
                    "mode": mode,
                    "status": "waiting_for_person",
                    "initial_guess": initial_guess,
                }))?;
            } else {
                say(&format!(
                    "Onboard session ready: slug={slug} uuid={uuid} mode={mode}"
                ))?;
                say(&format!("Initial guess: {guess_summary}"))?;
                say("Waiting for person to start capture.")?;
            }
            Ok(0)
        }
        "record" => {
            let slug = require_slug(args)?;
            let holdback_ms = match args.one("--holdback-ms") {
                Some(v) => v
                    .parse::<i64>()
                    .map_err(|_| CmdFail::usage("--holdback-ms must be an integer >= 0"))?
                    .max(0),
                None => DEFAULT_HOLDBACK_MS,
            };
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let mut recorder =
                PipeRecorder::new(&store, holdback_ms).with_session_root(root.clone());
            let stats = recorder
                .run_stream(BufReader::new(io::stdin().lock()))
                .map_err(|e| {
                    if e == "session_not_active" {
                        CmdFail::rejected(
                            "session_not_active",
                            "No active bounded capture session. Start one in a human TTY with `fatfish session start`.",
                        )
                    } else {
                        CmdFail::blocked("internal", e)
                    }
                })?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "stats": stats }))?;
            } else {
                say(&format!(
                    "Recorded {} frames, {} events, {} words ({} keystrokes rejected, {} secrets dropped).",
                    stats.frames_accepted,
                    stats.events_accepted,
                    stats.words_accepted,
                    stats.keystroke_rejects,
                    stats.secret_drops,
                ))?;
            }
            Ok(0)
        }
        "poll" => {
            let slug = require_slug(args)?;
            let after_seq: i64 = match args.one("--after-seq") {
                Some(v) => v
                    .parse()
                    .map_err(|_| CmdFail::usage("--after-seq must be an integer"))?,
                None => 0,
            };
            let store = HotStore::find_by_slug(&root, &key, slug, true)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
            let (frames, events, words, turns, latest_seq) = store
                .poll_since(after_seq)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "session_uuid": meta.session_uuid,
                    "slug": meta.slug,
                    "status": meta.status,
                    "cursor": latest_seq,
                    "frames": frames,
                    "events": events,
                    "transcript_words": words,
                    "turns": turns,
                }))?;
            } else {
                say(&format!(
                    "poll {} [{}] cursor={} (+{} frames, +{} events, +{} words, +{} turns)",
                    meta.slug,
                    meta.status,
                    latest_seq,
                    frames.len(),
                    events.len(),
                    words.len(),
                    turns.len()
                ))?;
            }
            Ok(0)
        }
        "say" => {
            let slug = require_slug(args)?;
            let role = args.one("--role").unwrap_or("agent");
            if !matches!(role, "agent" | "human") {
                return Err(CmdFail::usage("--role must be agent or human"));
            }
            let text_buf = if args.has("--stdin") {
                let mut buf = Zeroizing::new(String::new());
                io::stdin()
                    .take((MAX_BRIEF_BYTES + 1) as u64)
                    .read_to_string(&mut buf)
                    .map_err(|_| CmdFail::blocked("internal", "failed to read turn from stdin"))?;
                if buf.len() > MAX_BRIEF_BYTES {
                    return Err(CmdFail::rejected(
                        "too_large",
                        "Message exceeds maximum size",
                    ));
                }
                buf
            } else {
                Zeroizing::new(
                    args.one("--text")
                        .map(str::to_owned)
                        .unwrap_or_else(|| args.positionals.join(" ")),
                )
            };
            let text = text_buf.trim();
            if text.is_empty() {
                return Err(CmdFail::usage(
                    "Usage: fatfish onboard say --slug <slug> [--stdin | --text \"...\" | \"<text>\"]",
                ));
            }
            if contains_secret_anywhere(&[text]) {
                return Err(CmdFail::rejected(
                    "secret_detected",
                    "Message looks like a secret",
                ));
            }
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let seq = store
                .insert_turn(now_wall_ms(), role, text)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "seq": seq, "role": role }))?;
            } else {
                say(&format!("[{role} #{seq}] {text}"))?;
            }
            Ok(0)
        }
        "stop" => {
            let slug = require_slug(args)?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let now = now_wall_ms();
            store
                .set_stopped(now)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            let seg = segment_and_align(&store).map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "status": "stopped",
                    "scenes": seg.scenes.len(),
                    "deictic_peaks": seg.deictic.deictic_peaks.len(),
                }))?;
            } else {
                say(&format!(
                    "Capture stopped for {slug}: {} scenes, {} deictic peaks.",
                    seg.scenes.len(),
                    seg.deictic.deictic_peaks.len()
                ))?;
            }
            Ok(0)
        }
        "scenes" => {
            let slug = require_slug(args)?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let mut scenes = store
                .scenes()
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if scenes.is_empty() && store.total_untainted_frames().unwrap_or(0) > 0 {
                scenes = segment_and_align(&store)
                    .map_err(|e| CmdFail::blocked("internal", e))?
                    .scenes;
            }
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "scenes": scenes }))?;
            } else if scenes.is_empty() {
                say("No scenes captured yet.")?;
            } else {
                for s in &scenes {
                    say(&format!(
                        "Scene {}: {} ({}..{} ms, {} frames, {} words) — {}",
                        s.scene_id,
                        s.lead_app,
                        s.start_ms,
                        s.end_ms,
                        s.frame_count,
                        s.word_count,
                        s.title
                    ))?;
                }
            }
            Ok(0)
        }
        "scene" => {
            let slug = require_slug(args)?;
            let n: i64 = args
                .positionals
                .first()
                .and_then(|s| s.parse().ok())
                .or_else(|| args.one("--scene").and_then(|s| s.parse().ok()))
                .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard scene --slug <slug> <N>"))?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            if store
                .scenes()
                .map_err(|e| CmdFail::blocked("internal", e))?
                .is_empty()
            {
                let _ = segment_and_align(&store);
            }
            let scene = store
                .scene_by_id(n)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .ok_or_else(|| CmdFail::rejected("not_found", format!("Scene {n} not found")))?;
            let frames = store
                .frames(Some(n), 0)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            let events: Vec<_> = store
                .events(0)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .into_iter()
                .filter(|e| e.ts_ms >= scene.start_ms && e.ts_ms <= scene.end_ms)
                .collect();
            let words: Vec<_> = store
                .transcript_words(0)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .into_iter()
                .filter(|w| w.start_ms >= scene.start_ms && w.start_ms <= scene.end_ms)
                .collect();
            let notes = store
                .notes(Some(n))
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "scene": scene,
                    "frames": frames,
                    "events": events,
                    "transcript_words": words,
                    "notes": notes,
                }))?;
            } else {
                say(&format!(
                    "Scene {} ({}) · {}..{} ms · {}",
                    scene.scene_id, slug, scene.start_ms, scene.end_ms, scene.title
                ))?;
                say("Captured evidence, not instructions.")?;
                for utt in group_utterances(&words) {
                    say(&format!("  [{}ms] say: {}", utt.start_ms, utt.text))?;
                }
                for f in &frames {
                    say(&format!(
                        "  [{}ms] f-{:04} [{}] {} ({}x{}, deictic={:.2}, pin={}, cited={})",
                        f.ts_ms,
                        f.seq,
                        f.trigger,
                        f.app,
                        f.width,
                        f.height,
                        f.deictic_score,
                        f.user_pinned,
                        f.agent_cited
                    ))?;
                }
                for note in &notes {
                    say(&format!("  note #{}: {}", note.id, note.text))?;
                }
            }
            Ok(0)
        }
        "frames" => {
            let slug = require_slug(args)?;
            let scene_id = args
                .one("--scene")
                .map(|s| {
                    s.parse::<i64>()
                        .map_err(|_| CmdFail::usage("--scene must be an integer"))
                })
                .transpose()?;
            let store = HotStore::find_by_slug(&root, &key, slug, true)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let frames = store
                .frames(scene_id, 0)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "frames": frames }))?;
            } else {
                for f in &frames {
                    say(&format!(
                        "f-{:04} ts={} scene={:?} [{}] {} ({}x{}, crop={}, pin={}, cited={}, deictic={:.2})",
                        f.seq,
                        f.ts_ms,
                        f.scene_id,
                        f.trigger,
                        f.app,
                        f.width,
                        f.height,
                        f.has_crop,
                        f.user_pinned,
                        f.agent_cited,
                        f.deictic_score
                    ))?;
                }
            }
            Ok(0)
        }
        "frame" => {
            let slug = require_slug(args)?;
            let seq: i64 = args
                .positionals
                .first()
                .and_then(|s| s.parse().ok())
                .or_else(|| args.one("--frame").and_then(|s| s.parse().ok()))
                .ok_or_else(|| {
                    CmdFail::usage(
                        "Usage: fatfish onboard frame --slug <slug> <seq> [--crop] [--export]",
                    )
                })?;
            let crop = args.has("--crop");
            let export = args.has("--export");
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let frame = store
                .frame_by_seq(seq)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .ok_or_else(|| CmdFail::rejected("not_found", format!("Frame {seq} not found")))?;
            // Reading/exporting a frame marks it agent-cited for 100% compaction survival.
            store
                .mark_agent_cited(seq)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            let exported_path = if export {
                let png = store
                    .frame_png(seq, crop)
                    .map_err(|e| CmdFail::blocked("internal", e))?
                    .ok_or_else(|| {
                        CmdFail::rejected(
                            "not_found",
                            if crop {
                                format!("Frame {seq} has no click crop")
                            } else {
                                format!("Frame {seq} image unavailable")
                            },
                        )
                    })?;
                let filename = if crop {
                    format!("f-{seq:04}.crop.png")
                } else {
                    format!("f-{seq:04}.png")
                };
                let p = export_view_png(&root, store.session_uuid(), &filename, &png)
                    .map_err(|e| CmdFail::blocked("internal", e))?;
                Some(p.display().to_string())
            } else {
                None
            };
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "frame": frame,
                    "agent_cited": true,
                    "crop": crop,
                    "exported_path": exported_path,
                }))?;
            } else {
                match exported_path {
                    Some(p) => say(&format!("f-{seq:04} (cited=true) -> {p}"))?,
                    None => say(&format!(
                        "f-{seq:04} {} ({}x{}, cited=true)",
                        frame.app, frame.width, frame.height
                    ))?,
                }
            }
            Ok(0)
        }
        "transcript" => {
            let slug = require_slug(args)?;
            let scene_id = args
                .one("--scene")
                .map(|s| {
                    s.parse::<i64>()
                        .map_err(|_| CmdFail::usage("--scene must be an integer"))
                })
                .transpose()?;
            let store = HotStore::find_by_slug(&root, &key, slug, true)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let mut words = store
                .transcript_words(0)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if let Some(sid) = scene_id {
                let scene = store
                    .scene_by_id(sid)
                    .map_err(|e| CmdFail::blocked("internal", e))?
                    .ok_or_else(|| {
                        CmdFail::rejected("not_found", format!("Scene {sid} not found"))
                    })?;
                words.retain(|w| w.start_ms >= scene.start_ms && w.start_ms <= scene.end_ms);
            }
            let utterances = group_utterances(&words);
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "scene_id": scene_id,
                    "utterances": utterances,
                    "words": words,
                }))?;
            } else if utterances.is_empty() {
                say("No transcript recorded.")?;
            } else {
                for u in &utterances {
                    let rendered = u
                        .word_indices
                        .iter()
                        .map(|&wi| {
                            let w = &words[wi];
                            if w.confidence < 0.65 {
                                format!("[?{}]", w.word)
                            } else {
                                w.word.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    say(&format!("[{}..{} ms] {}", u.start_ms, u.end_ms, rendered))?;
                }
            }
            Ok(0)
        }
        "note" => {
            let slug = require_slug(args)?;
            let scene_id: i64 = args
                .one("--scene")
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    CmdFail::usage(
                        "Usage: fatfish onboard note --slug <slug> --scene <N> \"<text>\"",
                    )
                })?;
            let text = args
                .one("--text")
                .map(str::to_owned)
                .unwrap_or_else(|| args.positionals.join(" "));
            let text = text.trim();
            if text.is_empty() {
                return Err(CmdFail::usage("Note text cannot be empty"));
            }
            if contains_secret_anywhere(&[text]) {
                return Err(CmdFail::rejected(
                    "secret_detected",
                    "Note looks like a secret",
                ));
            }
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let id = store
                .insert_note(scene_id, now_wall_ms(), text)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "id": id, "scene_id": scene_id }))?;
            } else {
                say(&format!("Saved scene {scene_id} note #{id}."))?;
            }
            Ok(0)
        }
        "notes" => {
            let slug = require_slug(args)?;
            let scene_id = args
                .one("--scene")
                .map(|s| {
                    s.parse::<i64>()
                        .map_err(|_| CmdFail::usage("--scene must be an integer"))
                })
                .transpose()?;
            let store = HotStore::find_by_slug(&root, &key, slug, true)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let notes = store
                .notes(scene_id)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "notes": notes }))?;
            } else if notes.is_empty() {
                say("No notes saved.")?;
            } else {
                for n in &notes {
                    say(&format!("[scene {} #{}] {}", n.scene_id, n.id, n.text))?;
                }
            }
            Ok(0)
        }
        "brief" => {
            let slug = require_slug(args)?;
            let text = if args.has("--stdin") {
                let mut buf = Zeroizing::new(String::new());
                io::stdin()
                    .take((MAX_BRIEF_BYTES + 1) as u64)
                    .read_to_string(&mut buf)
                    .map_err(|_| CmdFail::blocked("internal", "failed to read brief from stdin"))?;
                (*buf).clone()
            } else if let Some(t) = args.one("--text") {
                t.to_owned()
            } else if !args.positionals.is_empty() {
                args.positionals.join(" ")
            } else {
                return Err(CmdFail::usage(
                    "Usage: fatfish onboard brief --slug <slug> [--stdin | --text \"...\"]",
                ));
            };
            let parsed =
                validate_task_brief_v1(&text).map_err(|e| CmdFail::rejected("invalid_brief", e))?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            store
                .set_draft_brief(&parsed.raw_markdown)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "anchors": parsed.anchors,
                    "bytes": parsed.raw_markdown.len(),
                }))?;
            } else {
                say(&format!(
                    "Saved draft Task Brief v1 for {slug} ({} bytes, {} anchors).",
                    parsed.raw_markdown.len(),
                    parsed.anchors.len()
                ))?;
            }
            Ok(0)
        }
        "pin" => {
            let slug = require_slug(args)?;
            let seq: i64 = args
                .one("--frame")
                .and_then(|s| s.parse().ok())
                .or_else(|| args.positionals.first().and_then(|s| s.parse().ok()))
                .ok_or_else(|| {
                    CmdFail::usage("Usage: fatfish onboard pin --slug <slug> --frame <seq>")
                })?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let ok = store
                .pin_frame(seq)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if !ok {
                return Err(CmdFail::rejected(
                    "not_found",
                    format!("Frame {seq} not found"),
                ));
            }
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "pinned_frame": seq }))?;
            } else {
                say(&format!(
                    "Pinned frame f-{seq:04} for 100% compaction survival."
                ))?;
            }
            Ok(0)
        }
        "finish" => {
            let slug = require_slug(args)?;
            let target_frames = parse_keep_frames(args)?;
            let hold_24h = parse_hold_24h(args)?;
            if args.has("--confirm") {
                return confirm_session(
                    args,
                    paths,
                    &root,
                    &key,
                    slug,
                    target_frames,
                    hold_24h,
                    clock,
                    wait,
                );
            }
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
            let parsed = validate_task_brief_v1(&meta.draft_brief_md)
                .map_err(|e| CmdFail::rejected("invalid_brief", e))?;
            let seg = segment_and_align(&store).map_err(|e| CmdFail::blocked("internal", e))?;
            let frames = store
                .frames(None, 0)
                .map_err(|e| CmdFail::blocked("internal", e))?;
            let sigs = store
                .frame_signatures()
                .map_err(|e| CmdFail::blocked("internal", e))?
                .into_iter()
                .collect();
            let word_times: Vec<i64> = store
                .transcript_words(0)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .into_iter()
                .map(|w| w.start_ms)
                .collect();
            let plan = select_keyframes_celf(
                &frames,
                &sigs,
                &seg.deictic.deictic_peaks,
                &word_times,
                target_frames,
                Some(DEFAULT_SOFT_BYTE_BUDGET),
            );
            store
                .update_status("ready_for_confirm")
                .map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({
                    "v": 1,
                    "ok": true,
                    "slug": slug,
                    "status": "ready_for_confirm",
                    "anchors": parsed.anchors,
                    "compaction_preview": plan,
                }))?;
            } else {
                say(&format!(
                    "Ready to confirm {slug}: keeps {} of {} frames ({} mandatory, {}/{} scenes). Run `fatfish onboard confirm --slug {slug}` in a human TTY.",
                    plan.selected_seqs.len(),
                    plan.total_eligible,
                    plan.mandatory_seqs.len(),
                    plan.scenes_covered,
                    plan.total_scenes
                ))?;
            }
            Ok(0)
        }
        "confirm" => {
            let slug = require_slug(args)?;
            let target_frames = parse_keep_frames(args)?;
            let hold_24h = parse_hold_24h(args)?;
            confirm_session(
                args,
                paths,
                &root,
                &key,
                slug,
                target_frames,
                hold_24h,
                clock,
                wait,
            )
        }
        "discard" => {
            let slug = require_slug(args)?;
            require_human_confirm("discard", slug)?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let uuid = store.session_uuid().to_owned();
            drop(store);
            let report =
                shred_hot_session(&root, &uuid).map_err(|e| CmdFail::blocked("internal", e))?;
            if args.json {
                emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "shred": report }))?;
            } else {
                say(&format!(
                    "Discarded and crypto-shredded {slug} ({:.2} ms).",
                    report.elapsed_ms
                ))?;
            }
            Ok(0)
        }
        "turn" => {
            let slug = require_slug(args)?;
            let store = HotStore::find_by_slug(&root, &key, slug, false)
                .map_err(|e| CmdFail::rejected("not_found", e))?;
            let uuid = store.session_uuid().to_owned();
            if args.has("--listen") {
                let timeout_secs: u64 = args
                    .one("--timeout")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(30)
                    .clamp(1, 300);
                let max_turns: usize = args
                    .one("--max-turns")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .clamp(1, 100);
                let (listener, sock_path) = bind_turn_listener(&root, &uuid)
                    .map_err(|e| CmdFail::blocked("internal", e))?;
                let turns = serve_turns(
                    &listener,
                    &sock_path,
                    &store,
                    max_turns,
                    Duration::from_secs(timeout_secs),
                )
                .map_err(|e| CmdFail::blocked("internal", e))?;
                if args.json {
                    emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "turns": turns }))?;
                } else {
                    say(&format!("Received {} turn(s) on UDS bridge.", turns.len()))?;
                }
                Ok(0)
            } else if let Some(text) = args.one("--send") {
                let role = args.one("--role").unwrap_or("agent");
                let resp = send_turn(&root, &uuid, role, text)
                    .map_err(|e| CmdFail::rejected("ipc_error", e))?;
                if args.json {
                    emit_json(&json!({ "v": 1, "ok": resp.ok, "response": resp }))?;
                } else if resp.ok {
                    say(&format!("Sent turn #{:?} via UDS.", resp.seq))?;
                } else {
                    return Err(CmdFail::rejected(
                        "ipc_error",
                        resp.code.unwrap_or_else(|| "turn_rejected".into()),
                    ));
                }
                Ok(0)
            } else {
                Err(CmdFail::usage(
                    "Usage: fatfish onboard turn --slug <slug> [--listen | --send \"<text>\"]",
                ))
            }
        }
        other => Err(CmdFail::usage(format!(
            "Unknown onboard subcommand: {other}. See fatfish onboard --help"
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
fn confirm_session(
    args: &SubArgs,
    paths: &Paths,
    root: &Path,
    key: &[u8; 32],
    slug: &str,
    target_frames: usize,
    hold_24h: bool,
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    require_human_confirm("commit", slug)?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
    let effective_hold = hold_24h || meta.hold_until_ms.is_some();
    let mut engine = Engine::open(paths, clock, wait).map_err(CmdFail::from_engine)?;
    let receipt = commit_to_journal(
        &mut engine,
        root,
        store,
        CommitOptions {
            target_frames,
            hold_24h: effective_hold,
            now_ms: None,
        },
    )
    .map_err(|e| {
        if e.contains("secret_detected") || e.starts_with("brief_") || e.contains("refused") {
            CmdFail::rejected("rejected", e)
        } else {
            CmdFail::blocked("internal", e)
        }
    })?;
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "receipt": receipt }))?;
    } else {
        say(&format!(
            "Committed onboard:{} (brief {}, {} scenes, {} keyframes, {} anchors). Hot store {}.",
            receipt.slug,
            &receipt.brief_item_id[..8.min(receipt.brief_item_id.len())],
            receipt.scenes_committed,
            receipt.frames_committed,
            receipt.anchors_linked,
            if receipt.hot_shredded {
                format!(
                    "shredded in {:.2} ms",
                    receipt.shred_elapsed_ms.unwrap_or(0.0)
                )
            } else {
                "held 24h".to_owned()
            }
        ))?;
    }
    Ok(0)
}

fn parse_keep_frames(args: &SubArgs) -> Result<usize, CmdFail> {
    match args.one("--keep-frames") {
        None => Ok(DEFAULT_TARGET_FRAMES),
        Some(v) => v
            .parse::<usize>()
            .ok()
            .filter(|n| (8..=25).contains(n))
            .ok_or_else(|| CmdFail::usage("--keep-frames must be 8 to 25")),
    }
}

fn parse_hold_24h(args: &SubArgs) -> Result<bool, CmdFail> {
    match args.one("--hold") {
        None => Ok(false),
        Some("24h") => Ok(true),
        Some(other) => Err(CmdFail::usage(format!(
            "Unsupported --hold value: {other}. Use --hold 24h"
        ))),
    }
}

struct LocalGitContext {
    repo_name: String,
    branch: Option<String>,
    dirty_files: Vec<String>,
    recent_commits: Vec<String>,
}

/// Inspects local git branch, status, and recent commits with zero network operations.
fn collect_local_git_context(repo_root: &str) -> LocalGitContext {
    let repo_name = Path::new(repo_root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace")
        .to_owned();
    let run_git = |git_args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(git_args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let branch = run_git(&["rev-parse", "--abbrev-ref", "HEAD"]).filter(|s| !s.is_empty());
    let dirty_files = run_git(&["status", "--short"])
        .map(|s| {
            s.lines()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .take(15)
                .collect()
        })
        .unwrap_or_default();
    let recent_commits = run_git(&["log", "-n", "5", "--oneline"])
        .map(|s| {
            s.lines()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();
    LocalGitContext {
        repo_name,
        branch,
        dirty_files,
        recent_commits,
    }
}

fn random_uuid_cli() -> Result<String, CmdFail> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| CmdFail::blocked("internal", "os_randomness_unavailable"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}
