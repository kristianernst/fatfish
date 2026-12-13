//! `fatfish session` and `fatfish onboard start|record` handlers.

use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Brief, Paths, Reader, Reads, sanitize_egress};
use fatfish::onboard::detector::DEFAULT_HOLDBACK_MS;
use fatfish::onboard::hot::{HOLD_24H_MS, HotMeta, HotStore, onboard_root};
use fatfish::onboard::record::PipeRecorder;
use fatfish::onboard::session::{
    DEFAULT_SESSION_DURATION_SECS, parse_duration_secs, start_session, status_session, stop_session,
};
use fatfish::onboard::{contains_secret_anywhere, now_wall_ms, slugify, validate_slug};
use serde_json::json;

use super::{CmdFail, SubArgs, emit_json, parse_hold_24h, require_human_tty, require_slug, say};

pub(super) fn run_session(args: &SubArgs, paths: &Paths) -> Result<u8, CmdFail> {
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

pub(super) fn start(
    args: &SubArgs,
    paths: &Paths,
    root: &Path,
    key: &[u8; 32],
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    let mode = args.one("--mode").unwrap_or("walkthrough");
    if !matches!(mode, "walkthrough" | "interview") {
        return Err(CmdFail::usage("--mode must be walkthrough or interview"));
    }
    let hold_24h = parse_hold_24h(args)?;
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
                    budget: 800,
                    since: Some("24h".to_owned()),
                    feeders: Vec::new(),
                    max_images: 0,
                    images_only: false,
                },
            )
            .ok()
        })
        .map(|raw| sanitize_egress(&raw).text)
        .unwrap_or_default();

    let now = now_wall_ms();
    let uuid = random_uuid_cli()?;
    let slug = match args.one("--slug") {
        Some(s) => {
            validate_slug(s)
                .map_err(|_| CmdFail::usage("Invalid --slug: use lowercase a-z, 0-9, -, _"))?;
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
        .filter(|l| !l.trim().is_empty() && !contains_secret_anywhere(&[l]))
        .take(16)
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
    let _store = HotStore::create(root, key, &meta).map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "session_uuid": uuid,
            "app_link": format!("fatfish://onboard/{slug}/{uuid}"),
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

pub(super) fn attach(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    if args.one("--session-id").is_none() {
        return Err(CmdFail::usage("attach requires --session-id"));
    }
    let store = super::open_store(args, root, key, slug, true)?;
    let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
    if meta.status != "waiting_for_person" {
        return Err(CmdFail::rejected(
            "not_waiting",
            "This walkthrough is no longer waiting",
        ));
    }
    let guess: serde_json::Value = serde_json::from_str(&meta.initial_guess_json)
        .map_err(|_| CmdFail::blocked("internal", "Invalid task context"))?;
    emit_json(
        &json!({"v":1, "ok":true, "slug":slug, "session_uuid":meta.session_uuid,
        "status":meta.status, "mode":meta.mode, "initial_guess":guess}),
    )?;
    Ok(0)
}

#[cfg(target_os = "macos")]
fn approve_walkthrough(slug: &str) -> bool {
    unsafe extern "C" {
        fn fatfish_allow_walkthrough(slug: *const std::ffi::c_char) -> i32;
    }
    let Ok(name) = std::ffi::CString::new(slug) else {
        return false;
    };
    // SAFETY: name is a valid NUL-terminated string for this synchronous call.
    unsafe { fatfish_allow_walkthrough(name.as_ptr()) == 1 }
}

#[cfg(not(target_os = "macos"))]
fn approve_walkthrough(_: &str) -> bool {
    false
}

pub(super) fn record(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let holdback_ms = match args.one("--holdback-ms") {
        Some(v) => v
            .parse::<i64>()
            .ok()
            .filter(|&n| n >= 0)
            .ok_or_else(|| CmdFail::usage("--holdback-ms must be an integer >= 0"))?,
        None => DEFAULT_HOLDBACK_MS,
    };
    let store = super::open_store(args, root, key, slug, false)?;
    let mut recorder = PipeRecorder::new(&store, holdback_ms);
    if args.has("--desktop") {
        // Only this pipe receives the grant. No reusable global capture session is created.
        if args.one("--session-id").is_none() || !args.json || args.has("--holdback-ms") {
            return Err(CmdFail::usage(
                "Desktop recording requires --session-id and --json",
            ));
        }
        if store
            .meta()
            .map_err(|e| CmdFail::blocked("internal", e))?
            .status
            != "waiting_for_person"
        {
            return Err(CmdFail::rejected(
                "not_waiting",
                "This walkthrough has already started or ended",
            ));
        }
        let status = status_session(root, None).map_err(|e| CmdFail::blocked("internal", e))?;
        let remaining = if status.active {
            if status.paused {
                return Err(CmdFail::rejected("session_not_active", "Capture is paused"));
            }
            recorder = recorder.with_session_root(root.to_path_buf());
            status.remaining_secs
        } else {
            if !approve_walkthrough(slug) {
                return Err(CmdFail::rejected(
                    "confirmation_declined",
                    "Walkthrough cancelled",
                ));
            }
            // Do not ignore a newly imposed allow-list or pause while the dialog was up.
            if status_session(root, None)
                .map_err(|e| CmdFail::blocked("internal", e))?
                .active
            {
                return Err(CmdFail::rejected(
                    "session_changed",
                    "Capture settings changed. Share again.",
                ));
            }
            DEFAULT_SESSION_DURATION_SECS
        };
        let terminal_session = recorder
            .begin_desktop(remaining)
            .map_err(|e| CmdFail::rejected("not_waiting", e))?;
        if let Err(e) = emit_json(
            &json!({"v":1,"ok":true,"session_uuid":store.session_uuid(),"remaining_secs":remaining,"terminal_session":terminal_session}),
        ) {
            let _ = store.set_stopped(now_wall_ms());
            return Err(e);
        }
    } else {
        recorder = recorder.with_session_root(root.to_path_buf());
    }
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
