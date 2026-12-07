//! `fatfish feed-shell`, `feed-transcripts`, `feed-codex` and `feed-cursor`:
//! the last 30 days of shell commands and of prompts typed to Claude Code,
//! the Codex CLI or the Cursor CLI, read from files on this machine. Like
//! feed-git, a re-run stores nothing new: each item is kept once, by its ref.
//! Anything that looks like it holds a secret is skipped here, not sent.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use fatfish_spikes::engine::{Engine, Status, looks_secret};
use fatfish_spikes::policy::clock::MonotonicClock;
use fatfish_spikes::policy::ids::Feeder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{
    Date, Month, OffsetDateTime, Time, UtcOffset, Weekday, format_description::well_known::Rfc3339,
};

use super::{Cli, Fail};

const DAYS: i64 = 30;
/// Lines per ingest call: 100 texts of at most 32 KiB stay under its 8 MiB cap.
const CHUNK: usize = 100;
const MAX_TEXT: usize = 32 * 1024;
/// A history without times keeps only its newest commands.
const UNTIMED: usize = 500;
/// Commands that say nothing about the work.
const TRIVIAL: &[&str] = &[
    "ls", "ll", "la", "l", "cd", "pwd", "clear", "exit", "history", "fg", "bg", "jobs",
];
/// Lowercase words that mark a command as likely to carry a secret.
const SENSITIVE: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "bearer",
    "credential",
    "private",
    "cookie",
];

#[derive(Debug, PartialEq)]
struct Command {
    at: Option<i64>,
    text: String,
}

/// zsh writes bytes 0x83..=0xa2 as 0x83 then the byte xor 0x20.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        match byte {
            0x83 => out.extend(iter.next().map(|b| b ^ 0x20)),
            _ => out.push(byte),
        }
    }
    out
}

/// zsh (plain or `: <start>:<elapsed>;<command>`, a trailing `\` continues it)
/// and bash (`#<start>` before a command when HISTTIMEFORMAT is set).
fn parse_history(bytes: &[u8]) -> Vec<Command> {
    let text = String::from_utf8_lossy(&unmetafy(bytes)).into_owned();
    let mut commands: Vec<Command> = Vec::new();
    let mut at = None;
    let mut open = false;
    for line in text.lines() {
        if open && let Some(last) = commands.last_mut() {
            last.text.push('\n');
            last.text.push_str(line);
            open = line.ends_with('\\');
            continue;
        }
        if let Some(digits) = line.strip_prefix('#')
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            at = digits.parse().ok();
            continue;
        }
        let (start, command) = match line
            .strip_prefix(": ")
            .and_then(|rest| rest.split_once(';'))
            .and_then(|(head, command)| Some((head.split(':').next()?.parse().ok()?, command)))
        {
            Some((start, command)) => (Some(start), command),
            None => (at.take(), line),
        };
        open = command.ends_with('\\');
        commands.push(Command {
            at: start,
            text: command.to_owned(),
        });
    }
    for command in &mut commands {
        if command.text.ends_with('\\') {
            command.text.pop();
        }
        command.text = command.text.replace("\\\n", "\n");
    }
    commands
}

fn trivial(command: &str) -> bool {
    let word = command.split_whitespace().next().unwrap_or("");
    word.is_empty() || TRIVIAL.contains(&word)
}

/// The engine's secret gate, plus what a shell line tends to hide a secret in:
/// a telling word, `user:pass@` in a URL, or a mysql password glued to `-p`.
fn sensitive_command(command: &str) -> bool {
    let lower = command.to_lowercase();
    let mysql = lower.starts_with("mysql") || lower.starts_with("mariadb");
    looks_secret(command)
        || SENSITIVE.iter().any(|word| lower.contains(word))
        || lower.split("://").skip(1).any(|rest| {
            let host = rest.split(['/', ' ']).next().unwrap_or("");
            host.contains('@') && host.split('@').next().is_some_and(|u| u.contains(':'))
        })
        || mysql
            && command
                .split_whitespace()
                .any(|word| word.len() > 2 && word.starts_with("-p"))
}

fn short_hash(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.replace_nanosecond(0)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_default()
}

/// Drop C0 controls but tab and newline, as feed-git does for a message.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\t' || *c == '\n')
        .collect()
}

fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Ingest lines for one history file, oldest first, and how many were skipped
/// as likely secrets.
fn shell_lines(bytes: &[u8], locator: &str, now: OffsetDateTime) -> (Vec<String>, usize) {
    let since = (now - time::Duration::days(DAYS)).unix_timestamp();
    let commands = parse_history(bytes);
    let untimed = commands.iter().filter(|c| c.at.is_none()).count();
    let mut skip_untimed = untimed.saturating_sub(UNTIMED);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for command in commands {
        if command.at.is_none() && skip_untimed > 0 {
            skip_untimed -= 1;
            continue;
        }
        let text = clean(command.text.trim());
        let at = command
            .at
            .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
        if trivial(&text)
            || text.len() > MAX_TEXT
            || at.is_some_and(|at| at.unix_timestamp() <= since || at > now)
        {
            continue;
        }
        if sensitive_command(&text) {
            secret += 1;
            continue;
        }
        let stamp = at.map(rfc3339);
        let reference = short_hash(&[stamp.as_deref().unwrap_or(""), &text]);
        let mut line = json!({"v": 1, "feeder": "shell", "text": text, "ref": reference,
            "locator": locator});
        if let Some(stamp) = stamp {
            line["captured"] = json!(stamp);
        }
        lines.push(line.to_string());
    }
    (lines, secret)
}

/// The prompt a person typed, from one Claude Code transcript line. Tool
/// results, subagent turns, slash-command echoes and compact summaries are
/// not prompts.
fn prompt(entry: &Value) -> Option<String> {
    let flag = |key| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
    if entry.get("type")?.as_str()? != "user"
        || flag("isSidechain")
        || flag("isMeta")
        || flag("isCompactSummary")
        || entry.get("toolUseResult").is_some()
    {
        return None;
    }
    let content = entry.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            if blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) != Some("text"))
            {
                return None;
            }
            let texts: Vec<&str> = blocks
                .iter()
                .filter_map(|b| b.get("text")?.as_str())
                .collect();
            texts.join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') || text.starts_with("[Request interrupted") {
        return None;
    }
    Some(clean(cut(text, MAX_TEXT)))
}

/// Ingest lines for one transcript file, and how many prompts were skipped as
/// likely secrets. `fallback` names the project when a line has no `cwd`.
fn transcript_lines(bytes: &[u8], fallback: &str, now: OffsetDateTime) -> (Vec<String>, usize) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        let Some(text) = prompt(&entry) else {
            continue;
        };
        let Some(uuid) = entry.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        let Some(at) = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        if looks_secret(&text) {
            secret += 1;
            continue;
        }
        let locator = entry
            .get("cwd")
            .and_then(Value::as_str)
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        lines.push(
            json!({"v": 1, "feeder": "transcript", "text": text, "ref": cut(uuid, 200),
                "locator": locator, "captured": rfc3339(at.to_offset(time::UtcOffset::UTC))})
            .to_string(),
        );
    }
    (lines, secret)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `$HISTFILE`, else `~/.zsh_history` and `~/.bash_history`, those that exist.
fn history_files() -> Vec<PathBuf> {
    if let Some(file) = std::env::var_os("HISTFILE") {
        return vec![PathBuf::from(file)];
    }
    let Some(home) = home() else {
        return Vec::new();
    };
    [".zsh_history", ".bash_history"]
        .into_iter()
        .map(|name| home.join(name))
        .filter(|path| path.is_file())
        .collect()
}

/// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
fn transcripts_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir).join("projects")),
        None => Some(home()?.join(".claude").join("projects")),
    }
}

/// `*.jsonl` one level under each project folder, changed in the last 30 days.
/// Subagent transcripts sit deeper and are left out.
fn transcript_files(root: &Path) -> Vec<(PathBuf, String)> {
    let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(ft) = project.file_type() else {
            continue;
        };
        // Do not follow project-dir symlinks (cycle / escape).
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = clean(&project.file_name().to_string_lossy());
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let path = entry.path();
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at >= since);
            if recent && path.extension().is_some_and(|e| e == "jsonl") {
                files.push((path, name.clone()));
            }
        }
    }
    files.sort();
    files
}

/// Known Codex rollout outer `type` values. Anything else is an unknown shape.
const CODEX_OUTER: &[&str] = &[
    "session_meta",
    "turn_context",
    "response_item",
    "event_msg",
    "token_usage_record",
    "world_state",
];

/// Injected context markers from openai/codex contextual_user_message.rs /
/// protocol.rs. A whole input_text part that starts with one is dropped.
const CODEX_INJECTED: &[&str] = &[
    "# AGENTS.md instructions",
    "<environment_context>",
    "<environments_instructions>",
    "<apps_instructions>",
    "<skills_instructions>",
    "<plugins_instructions>",
    "<user_instructions>",
    "<user_shell_command>",
    "<subagent_notification>",
    "<tools>",
    "<collaboration_mode>",
    "<multi_agent_mode>",
    "<realtime_conversation>",
    "<context_window>",
    "<context_window_guidance>",
];

const CODEX_USER_BEGIN: &str = "## My request for Codex:";

#[derive(Default, Debug, PartialEq)]
struct CodexSkip {
    unknown_outer: usize,
    unknown_payload: usize,
    unknown_role: usize,
    unknown_shape: usize,
    bad_timestamp: usize,
}

impl CodexSkip {
    fn total(&self) -> usize {
        self.unknown_outer
            + self.unknown_payload
            + self.unknown_role
            + self.unknown_shape
            + self.bad_timestamp
    }

    fn report(&self) {
        let n = self.total();
        if n == 0 {
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        let label = if self.bad_timestamp == n {
            "bad timestamp"
        } else {
            "unknown shape"
        };
        eprintln!("skipped {n} line{s} ({label})");
        let parts = [
            ("unknown outer type", self.unknown_outer),
            ("unknown payload type", self.unknown_payload),
            ("unknown role", self.unknown_role),
            ("unknown shape", self.unknown_shape),
            ("bad timestamp", self.bad_timestamp),
        ];
        let detail: Vec<String> = parts
            .into_iter()
            .filter(|(_, c)| *c > 0)
            .map(|(name, c)| format!("{c} {name}"))
            .collect();
        if detail.len() > 1 {
            eprintln!("  ({})", detail.join(", "));
        }
    }
}

fn injected_context(text: &str) -> bool {
    let text = text.trim_start();
    CODEX_INJECTED.iter().any(|m| text.starts_with(m))
}

/// Drop the Codex harness prefix when it anchors the part (openai/codex layout).
/// A typed prompt that quotes the phrase keeps its first half — never `find`
/// over the whole part.
fn strip_codex_prefix(text: &str) -> &str {
    let text = text.trim_start();
    match text.strip_prefix(CODEX_USER_BEGIN) {
        Some(rest) => rest.trim(),
        None => text.trim(),
    }
}

/// User prompt text from one Codex response_item payload, or None to skip
/// quietly (injected / empty / non-user). Err means unknown shape to count.
fn codex_prompt(payload: &Value) -> Result<Option<String>, ()> {
    let Some(kind) = payload.get("type").and_then(Value::as_str) else {
        return Err(());
    };
    match kind {
        "message" => {}
        // Known non-prompt response_item kinds: skip quietly.
        "reasoning"
        | "function_call"
        | "function_call_output"
        | "custom_tool_call"
        | "custom_tool_call_output"
        | "agent_message"
        | "web_search_call"
        | "image_generation_call"
        | "local_shell_call"
        | "local_shell_call_output"
        | "compaction" => return Ok(None),
        _ => return Err(()),
    }
    let Some(role) = payload.get("role").and_then(Value::as_str) else {
        return Err(());
    };
    match role {
        "user" => {}
        "assistant" | "developer" | "system" | "tool" => return Ok(None),
        _ => return Err(()),
    }
    let Some(Value::Array(parts)) = payload.get("content") else {
        return Err(());
    };
    let mut texts = Vec::new();
    for part in parts {
        let Some(ptype) = part.get("type").and_then(Value::as_str) else {
            return Err(());
        };
        // Only input_text is a typed prompt part; images and other attachments drop.
        if ptype != "input_text" {
            continue;
        }
        let Some(text) = part.get("text").and_then(Value::as_str) else {
            return Err(());
        };
        if injected_context(text) {
            continue;
        }
        let text = strip_codex_prefix(text);
        if !text.is_empty() {
            texts.push(text);
        }
    }
    let text = texts.join("\n");
    let text = text.trim();
    // Strip injected context before the empty check (and before secret skip).
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(clean(cut(text, MAX_TEXT))))
}

/// Ingest lines for one Codex rollout. `thread_id` is SessionMeta.id, stable
/// across resume/revert (openai/codex keeps id; forked_from_id marks a fork).
///
/// Ref is `{thread_id}:{n}` where `n` is the 1-based count of user-typed
/// prompts in this file (after injected-context strip). Never prompt text.
///
/// Line `ordinal` is NOT used: openai/codex `RolloutOrdinalState::Legacy`
/// writes `None` and `RolloutLineRef` skips serializing it
/// (`codex-rs/rollout/src/ordinal.rs`, `recorder.rs` RolloutLineRef). Only
/// paginated history carries ordinals. Fake CLI rollouts in
/// `codex-rs/app-server/tests/common/rollout.rs` have timestamp/type/payload
/// only. Counting user prompts in file order stays stable when a resume
/// rewrites earlier turns into a new file under the same id; a fork gets a
/// new id so refs cannot collide. Out-of-window and secret prompts still
/// advance `n` so aging out of the 30-day window does not renumber later refs.
fn codex_lines(
    bytes: &[u8],
    thread_id: &str,
    locator: &str,
    now: OffsetDateTime,
) -> (Vec<String>, usize, CodexSkip) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret, mut skip) = (Vec::new(), 0, CodexSkip::default());
    let mut prompt_n: u64 = 0;
    for raw in bytes.split(|b| *b == b'\n') {
        if raw.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            skip.unknown_shape += 1;
            continue;
        };
        let Some(outer) = entry.get("type").and_then(Value::as_str) else {
            skip.unknown_shape += 1;
            continue;
        };
        if !CODEX_OUTER.contains(&outer) {
            skip.unknown_outer += 1;
            continue;
        }
        if outer != "response_item" {
            continue;
        }
        let Some(payload) = entry.get("payload") else {
            skip.unknown_shape += 1;
            continue;
        };
        let text = match codex_prompt(payload) {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(()) => {
                // Distinguish unknown payload type vs role when we can.
                match payload.get("type").and_then(Value::as_str) {
                    Some("message") => match payload.get("role").and_then(Value::as_str) {
                        Some("user") | None => skip.unknown_shape += 1,
                        Some(_) => skip.unknown_role += 1,
                    },
                    Some(_) => skip.unknown_payload += 1,
                    None => skip.unknown_shape += 1,
                }
                continue;
            }
        };
        // Advance before time/secret filters so refs stay fixed as prompts age out.
        prompt_n += 1;
        let Some(at) = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            skip.bad_timestamp += 1;
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        if looks_secret(&text) {
            secret += 1;
            continue;
        }
        let reference = cut(&format!("{thread_id}:{prompt_n}"), 200).to_owned();
        lines.push(
            json!({"v": 1, "feeder": "codex", "text": text, "ref": reference,
                "locator": locator, "captured": rfc3339(at.to_offset(time::UtcOffset::UTC))})
            .to_string(),
        );
    }
    (lines, secret, skip)
}

/// `$CODEX_HOME`, else `~/.codex`. Tests point both at a temp dir.
fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home()?.join(".codex")),
    }
}

fn codex_sessions_dir() -> Option<PathBuf> {
    Some(codex_home()?.join("sessions"))
}

/// Read session_meta from a rollout: thread id, optional parent_thread_id, cwd.
fn codex_meta(bytes: &[u8]) -> Option<(String, bool, String)> {
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        if entry.get("type").and_then(Value::as_str) != Some("session_meta") {
            continue;
        }
        let payload = entry.get("payload")?;
        let id = payload
            .get("id")
            .or_else(|| payload.get("session_id"))
            .and_then(Value::as_str)?;
        let sub = payload
            .get("parent_thread_id")
            .map(|v| !v.is_null())
            .unwrap_or(false);
        let locator = payload
            .get("cwd")
            .and_then(Value::as_str)
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "codex".into());
        return Some((id.to_owned(), sub, locator));
    }
    None
}

/// Plain `*.jsonl` under `sessions/YYYY/MM/DD/`. `.jsonl.zst` is a documented
/// gap and is never opened. Sub-agent rollouts (parent_thread_id set) are
/// skipped after a meta peek.
fn codex_files(root: &Path) -> Vec<PathBuf> {
    let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Skip all symlinks — no follow into cycles or outside the root.
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Plain .jsonl only — never .jsonl.zst.
            if !name.ends_with(".jsonl") || name.ends_with(".jsonl.zst") {
                continue;
            }
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at >= since);
            if recent {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Harness-injected `<user_query>` prefixes (CursorDump parser.rs INJECTED_QUERY_PREFIXES,
/// observed July 2026 — UNVERIFIED against an official Cursor schema).
const CURSOR_INJECTED_QUERY_PREFIXES: &[&str] = &[
    "The beginning of the above subagent result",
    "The above subagent result",
    "A subagent has completed",
    "The background shell command",
    "Briefly inform the user about the task result",
];

#[derive(Default, Debug, PartialEq)]
struct CursorSkip {
    unknown_role: usize,
    unknown_shape: usize,
    bad_timestamp: usize,
    /// Birth older than the 30-day window: whole session (no parsed times), or
    /// the leading untagged run before the first harness tag.
    old_session: usize,
}

impl CursorSkip {
    fn total(&self) -> usize {
        self.unknown_role + self.unknown_shape + self.bad_timestamp + self.old_session
    }

    fn report(&self) {
        let n = self.total();
        if n == 0 {
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        let label = if self.old_session == n {
            "old session"
        } else if self.bad_timestamp == n {
            "bad timestamp"
        } else {
            "unknown shape"
        };
        eprintln!("skipped {n} line{s} ({label})");
        let parts = [
            ("unknown role", self.unknown_role),
            ("unknown shape", self.unknown_shape),
            ("bad timestamp", self.bad_timestamp),
            ("old session", self.old_session),
        ];
        let detail: Vec<String> = parts
            .into_iter()
            .filter(|(_, c)| *c > 0)
            .map(|(name, c)| format!("{c} {name}"))
            .collect();
        if detail.len() > 1 {
            eprintln!("  ({})", detail.join(", "));
        }
    }
}

/// Inner text of the first `<tag>…</tag>` pair, if any.
fn cursor_tag<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    let inner = text[start..end].trim();
    (!inner.is_empty()).then_some(inner)
}

/// Exact harness shape (UNVERIFIED): `Weekday, Mon D, YYYY, H:MM AM/PM (UTC±H[:MM])`.
/// Weekday must match the calendar date; a mismatch rejects the parse (fall back).
fn cursor_parse_harness_time(raw: &str) -> Option<OffsetDateTime> {
    let s = raw.trim();
    // Weekday,
    let (weekday_s, rest) = s.split_once(", ")?;
    let want_weekday = match weekday_s {
        "Monday" => Weekday::Monday,
        "Tuesday" => Weekday::Tuesday,
        "Wednesday" => Weekday::Wednesday,
        "Thursday" => Weekday::Thursday,
        "Friday" => Weekday::Friday,
        "Saturday" => Weekday::Saturday,
        "Sunday" => Weekday::Sunday,
        _ => return None,
    };
    // Mon D, YYYY, H:MM AM/PM (UTC±…)
    let (month_s, rest) = rest.split_once(' ')?;
    let month = match month_s {
        "Jan" => Month::January,
        "Feb" => Month::February,
        "Mar" => Month::March,
        "Apr" => Month::April,
        "May" => Month::May,
        "Jun" => Month::June,
        "Jul" => Month::July,
        "Aug" => Month::August,
        "Sep" => Month::September,
        "Oct" => Month::October,
        "Nov" => Month::November,
        "Dec" => Month::December,
        _ => return None,
    };
    let (day_s, rest) = rest.split_once(", ")?;
    if day_s.is_empty() || !day_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u8 = day_s.parse().ok()?;
    let (year_s, rest) = rest.split_once(", ")?;
    if year_s.len() != 4 || !year_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i32 = year_s.parse().ok()?;
    let (time_s, rest) = rest.split_once(' ')?;
    let (hour_s, minute_s) = time_s.split_once(':')?;
    if hour_s.is_empty()
        || minute_s.len() != 2
        || !hour_s.bytes().all(|b| b.is_ascii_digit())
        || !minute_s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hour12: u8 = hour_s.parse().ok()?;
    let minute: u8 = minute_s.parse().ok()?;
    if !(1..=12).contains(&hour12) || minute > 59 {
        return None;
    }
    let (ampm, rest) = rest.split_once(' ')?;
    let hour24 = match ampm {
        "AM" => {
            if hour12 == 12 {
                0
            } else {
                hour12
            }
        }
        "PM" => {
            if hour12 == 12 {
                12
            } else {
                hour12 + 12
            }
        }
        _ => return None,
    };
    let offset_s = rest.strip_prefix('(')?.strip_suffix(')')?;
    let offset_body = offset_s.strip_prefix("UTC")?;
    let (sign, body) = match offset_body.chars().next()? {
        '+' => (1i8, &offset_body[1..]),
        '-' => (-1i8, &offset_body[1..]),
        _ => return None,
    };
    if body.is_empty() {
        return None;
    }
    let (oh_s, om_s) = match body.split_once(':') {
        Some((h, m)) => {
            if m.len() != 2 || !m.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (h, m)
        }
        None => (body, "00"),
    };
    if oh_s.is_empty() || oh_s.len() > 2 || !oh_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let oh: i8 = oh_s.parse().ok()?;
    let om: i8 = om_s.parse().ok()?;
    if om > 59 {
        return None;
    }
    let offset = UtcOffset::from_hms(sign * oh, sign * om, 0).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    // Reject weekday mismatch — fall back rather than trust a corrupted tag.
    if date.weekday() != want_weekday {
        return None;
    }
    let time = Time::from_hms(hour24, minute, 0).ok()?;
    Some(OffsetDateTime::new_in_offset(date, time, offset))
}

/// Parse `<timestamp>…</timestamp>` when it matches the exact harness shape.
/// Only the harness prefix before the first `<user_query>` is searched — a
/// typed or pasted prompt that quotes this shape must not set its own time.
fn cursor_tagged_time(text: &str) -> Option<OffsetDateTime> {
    let prefix = match text.find("<user_query>") {
        Some(i) => &text[..i],
        None => text,
    };
    cursor_parse_harness_time(cursor_tag(prefix, "timestamp")?)
}

/// Join every `<user_query>…</user_query>` body (CursorDump extract_user_query).
fn cursor_user_query(text: &str) -> Option<String> {
    let mut queries = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<user_query>") {
        let after = &rest[start + "<user_query>".len()..];
        if let Some(end) = after.find("</user_query>") {
            let q = after[..end].trim();
            if !q.is_empty() {
                queries.push(q.to_owned());
            }
            rest = &after[end + "</user_query>".len()..];
        } else {
            let q = after.trim();
            if !q.is_empty() {
                queries.push(q.to_owned());
            }
            break;
        }
    }
    if queries.is_empty() {
        None
    } else {
        Some(queries.join("\n\n"))
    }
}

fn cursor_injected_query(query: &str) -> bool {
    let q = query.trim_start();
    CURSOR_INJECTED_QUERY_PREFIXES
        .iter()
        .any(|p| q.starts_with(p))
}

struct CursorPrompt {
    text: String,
    /// Own time from an exact `<timestamp>` tag (JSON RFC3339 filled in by caller).
    own_at: Option<OffsetDateTime>,
}

/// Typed prompt from one Cursor JSONL record, or None to skip quietly.
/// Err means unknown shape to count. Strip injected context before secret/empty.
/// The `<timestamp>` prefix is never part of the stored text (only `<user_query>` is kept).
fn cursor_prompt(entry: &Value) -> Result<Option<CursorPrompt>, ()> {
    // Control records: {"type":"turn_ended",…} — quiet skip (CursorDump).
    if entry.get("type").and_then(Value::as_str) == Some("turn_ended") {
        return Ok(None);
    }
    let Some(role) = entry.get("role").and_then(Value::as_str) else {
        return Err(());
    };
    match role {
        "user" => {}
        "assistant" => return Ok(None),
        _ => return Err(()),
    }
    let Some(content) = entry.get("message").and_then(|m| m.get("content")) else {
        return Err(());
    };
    let mut texts = Vec::new();
    match content {
        Value::Array(parts) => {
            for part in parts {
                let Some(ptype) = part.get("type").and_then(Value::as_str) else {
                    return Err(());
                };
                match ptype {
                    "text" => {
                        let Some(text) = part.get("text").and_then(Value::as_str) else {
                            return Err(());
                        };
                        texts.push(text);
                    }
                    // tool_use and other attachments: drop quietly for user rows.
                    "tool_use" => continue,
                    _ => continue,
                }
            }
        }
        Value::String(s) => texts.push(s.as_str()),
        _ => return Err(()),
    }
    let joined = texts.join("\n");
    // Tag parse before stripping to user_query; malformed tags fall back (not an error).
    let tagged = cursor_tagged_time(&joined);
    // Strip to <user_query> before secret/empty (no tag => harness context only).
    let Some(query) = cursor_user_query(&joined) else {
        return Ok(None);
    };
    if cursor_injected_query(&query) {
        return Ok(None);
    }
    let text = query.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(CursorPrompt {
        text: clean(cut(text, MAX_TEXT)),
        own_at: tagged,
    }))
}

/// Ingest lines for one Cursor agent-transcript JSONL.
///
/// Ref is `{session_id}:{n}` where `n` is the 1-based count of typed user
/// prompts in this file (after injected strip), matching the Codex feeder.
/// Session id is the transcript directory / file stem (CursorDump / agf:
/// path is identity; ids alone are not unique once subagents reuse them).
/// Out-of-window and secret prompts still advance `n`.
///
/// Times: exact `<timestamp>` harness tag (or RFC3339 JSON field) when present,
/// looked up only in the harness prefix before `<user_query>`. Prompts with no
/// own time: if any prompt in the file has a parsed time, use the last parsed
/// time before them, or the first parsed time for prompts that appear before
/// any tag — unless `file_birth` is present and older than the 30-day window,
/// in which case that leading untagged run is skipped as `old session` (a
/// later tag must not make early prompts look newer than the session birth).
/// If the file has no parsed times at all, use `file_mtime`, but when
/// `file_birth` is present and older than the window skip every prompt as
/// `old session`. When birth is young or unavailable, keep the prior carry /
/// mtime behaviour.
fn cursor_lines(
    bytes: &[u8],
    session_id: &str,
    locator: &str,
    file_mtime: OffsetDateTime,
    file_birth: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> (Vec<String>, usize, CursorSkip) {
    let since = now - time::Duration::days(DAYS);
    let (mut secret, mut skip) = (0, CursorSkip::default());
    let mut prompts: Vec<(CursorPrompt, bool)> = Vec::new();
    for raw in bytes.split(|b| *b == b'\n') {
        if raw.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            skip.unknown_shape += 1;
            continue;
        };
        match cursor_prompt(&entry) {
            Ok(Some(mut prompt)) => {
                let mut bad_time = false;
                match entry.get("timestamp") {
                    None => {}
                    Some(Value::String(s)) => match OffsetDateTime::parse(s, &Rfc3339) {
                        Ok(at) => {
                            if prompt.own_at.is_none() {
                                prompt.own_at = Some(at);
                            }
                        }
                        Err(_) => bad_time = true,
                    },
                    Some(_) => bad_time = true,
                }
                prompts.push((prompt, bad_time));
            }
            Ok(None) => continue,
            Err(()) => match entry.get("role").and_then(Value::as_str) {
                Some("user") | None => skip.unknown_shape += 1,
                Some("assistant") => skip.unknown_shape += 1,
                Some(_) => skip.unknown_role += 1,
            },
        }
    }

    let first_parsed = prompts
        .iter()
        .find_map(|(p, bad)| if *bad { None } else { p.own_at });
    let birth_old = file_birth.is_some_and(|birth| birth <= since);
    if first_parsed.is_none() && birth_old {
        skip.old_session += prompts.len();
        return (Vec::new(), 0, skip);
    }

    let mut lines = Vec::new();
    let mut prompt_n: u64 = 0;
    let mut last_parsed: Option<OffsetDateTime> = None;
    for (prompt, bad_time) in prompts {
        prompt_n += 1;
        if bad_time {
            skip.bad_timestamp += 1;
            continue;
        }
        let at = if let Some(own) = prompt.own_at {
            last_parsed = Some(own);
            own
        } else if let Some(first) = first_parsed {
            // Leading untagged with an old birth: do not borrow a later tag.
            if last_parsed.is_none() && birth_old {
                skip.old_session += 1;
                continue;
            }
            // Before the first parsed tag: first parsed. After: last parsed before.
            last_parsed.unwrap_or(first)
        } else {
            file_mtime
        };
        if at <= since || at > now {
            continue;
        }
        if looks_secret(&prompt.text) {
            secret += 1;
            continue;
        }
        let reference = cut(&format!("{session_id}:{prompt_n}"), 200).to_owned();
        lines.push(
            json!({"v": 1, "feeder": "cursor", "text": prompt.text, "ref": reference,
                "locator": locator, "captured": rfc3339(at.to_offset(UtcOffset::UTC))})
            .to_string(),
        );
    }
    (lines, secret, skip)
}

/// `$CURSOR_CONFIG_DIR`, else `~/.cursor`. Third-party readers (deja-vu) use
/// CURSOR_CONFIG_DIR; official Cursor docs for this env are UNVERIFIED.
fn cursor_home() -> Option<PathBuf> {
    match std::env::var_os("CURSOR_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home()?.join(".cursor")),
    }
}

fn cursor_projects_dir() -> Option<PathBuf> {
    Some(cursor_home()?.join("projects"))
}

/// `*.jsonl` under each project's `agent-transcripts/`: nested
/// `<session>/<session>.jsonl` (current) or flat `*.jsonl` (older). Never
/// opens `subagents/`. Symlinks are skipped (no follow).
fn cursor_files(root: &Path) -> Vec<(PathBuf, String, String)> {
    let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(ft) = project.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let locator = clean(&project.file_name().to_string_lossy());
        let transcripts = project.path().join("agent-transcripts");
        let Ok(tmeta) = fs::symlink_metadata(&transcripts) else {
            continue;
        };
        if tmeta.file_type().is_symlink() || !tmeta.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&transcripts) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "subagents" {
                    continue;
                }
                let nested = path.join(format!("{name}.jsonl"));
                let Ok(meta) = fs::symlink_metadata(&nested) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.is_file() {
                    continue;
                }
                let recent = meta.modified().is_ok_and(|at| at >= since);
                if recent {
                    files.push((nested, name, locator.clone()));
                }
            } else if ft.is_file() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.ends_with(".jsonl") {
                    continue;
                }
                let session = name.trim_end_matches(".jsonl").to_owned();
                let recent = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|at| at >= since);
                if recent {
                    files.push((path, session, locator.clone()));
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

impl Cli {
    pub(super) fn feed_shell(&self, wait: Duration) -> Result<u8, Fail> {
        let files = match self.args.words.is_empty() {
            true => history_files(),
            false => self.args.words.iter().map(PathBuf::from).collect(),
        };
        if files.is_empty() {
            eprintln!("No shell history found. Pass a history file, for example ~/.zsh_history");
            return Ok(1);
        }
        let now = OffsetDateTime::now_utc();
        let (mut lines, mut secret) = (Vec::new(), 0);
        for file in &files {
            let Ok(bytes) = fs::read(file) else {
                eprintln!("feed-shell: could not read {}", file.display());
                return Ok(1);
            };
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let locator = clean(name.trim_start_matches('.'));
            let (more, skipped) = shell_lines(&bytes, &locator, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed(&lines, secret, "command", wait)
    }

    pub(super) fn feed_transcripts(&self, wait: Duration) -> Result<u8, Fail> {
        match self.args.words.as_slice() {
            [] | [_] => {}
            _ => {
                return Err(Fail::Usage(
                    "feed-transcripts takes at most one folder. See fatfish feed-transcripts --help"
                        .into(),
                ));
            }
        };
        // Consent before any walk/read of the projects tree (same admit path as ingest).
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        if let Some(hold) = engine.source_hold(Feeder::Transcript)? {
            return self.report(&[Status::Refused {
                feeder: Feeder::Transcript,
                hold,
            }]);
        }
        let root = match self.args.words.as_slice() {
            [] => transcripts_dir(),
            [dir] => Some(PathBuf::from(dir)),
            _ => unreachable!(),
        };
        let Some(root) = root.filter(|root| root.is_dir()) else {
            eprintln!(
                "No Claude Code transcripts found. Pass the folder, for example ~/.claude/projects"
            );
            return Ok(1);
        };
        let now = OffsetDateTime::now_utc();
        let (mut lines, mut secret) = (Vec::new(), 0);
        for (file, project) in transcript_files(&root) {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let (more, skipped) = transcript_lines(&bytes, &project, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed_into(&mut engine, &lines, secret, "prompt")
    }

    pub(super) fn feed_codex(&self, wait: Duration) -> Result<u8, Fail> {
        match self.args.words.as_slice() {
            [] | [_] => {}
            _ => {
                return Err(Fail::Usage(
                    "feed-codex takes at most one folder. See fatfish feed-codex --help".into(),
                ));
            }
        };
        // Consent before any walk/read of sessions (same admit path as ingest).
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        if let Some(hold) = engine.source_hold(Feeder::Codex)? {
            return self.report(&[Status::Refused {
                feeder: Feeder::Codex,
                hold,
            }]);
        }
        let root = match self.args.words.as_slice() {
            [] => codex_sessions_dir(),
            [dir] => {
                let path = PathBuf::from(dir);
                // Accept CODEX_HOME or its sessions/ folder.
                if path.join("sessions").is_dir() {
                    Some(path.join("sessions"))
                } else {
                    Some(path)
                }
            }
            _ => unreachable!(),
        };
        let Some(root) = root.filter(|root| root.is_dir()) else {
            eprintln!("No Codex sessions found. Pass the folder, for example ~/.codex/sessions");
            return Ok(1);
        };
        // Capture-sensitive: never resolve under a real home agent dir in tests.
        // Production callers pass an explicit root or CODEX_HOME / HOME.
        let (mut lines, mut secret, mut skip) = (Vec::new(), 0, CodexSkip::default());
        let now = OffsetDateTime::now_utc();
        for file in codex_files(&root) {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let Some((thread_id, is_sub, locator)) = codex_meta(&bytes) else {
                skip.unknown_shape += 1;
                continue;
            };
            if is_sub {
                continue;
            }
            let (more, skipped, more_skip) = codex_lines(&bytes, &thread_id, &locator, now);
            lines.extend(more);
            secret += skipped;
            skip.unknown_outer += more_skip.unknown_outer;
            skip.unknown_payload += more_skip.unknown_payload;
            skip.unknown_role += more_skip.unknown_role;
            skip.unknown_shape += more_skip.unknown_shape;
            skip.bad_timestamp += more_skip.bad_timestamp;
        }
        skip.report();

        self.feed_into(&mut engine, &lines, secret, "prompt")
    }

    pub(super) fn feed_cursor(&self, wait: Duration) -> Result<u8, Fail> {
        match self.args.words.as_slice() {
            [] | [_] => {}
            _ => {
                return Err(Fail::Usage(
                    "feed-cursor takes at most one folder. See fatfish feed-cursor --help".into(),
                ));
            }
        };
        // Consent before any walk/read of projects (same admit path as ingest).
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        if let Some(hold) = engine.source_hold(Feeder::Cursor)? {
            return self.report(&[Status::Refused {
                feeder: Feeder::Cursor,
                hold,
            }]);
        }
        let root = match self.args.words.as_slice() {
            [] => cursor_projects_dir(),
            [dir] => {
                let path = PathBuf::from(dir);
                // Accept CURSOR_CONFIG_DIR / ~/.cursor or its projects/ folder.
                if path.join("projects").is_dir() {
                    Some(path.join("projects"))
                } else {
                    Some(path)
                }
            }
            _ => unreachable!(),
        };
        let Some(root) = root.filter(|root| root.is_dir()) else {
            eprintln!(
                "No Cursor CLI transcripts found. Pass the folder, for example ~/.cursor/projects"
            );
            return Ok(1);
        };
        let (mut lines, mut secret, mut skip) = (Vec::new(), 0, CursorSkip::default());
        let now = OffsetDateTime::now_utc();
        for (file, session_id, locator) in cursor_files(&root) {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let meta = fs::metadata(&file).ok();
            let system_to_odt = |st: SystemTime| {
                let secs = st.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
                OffsetDateTime::from_unix_timestamp(secs).ok()
            };
            let file_mtime = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(system_to_odt)
                .unwrap_or(now);
            // Birth time (statx btime / macOS creation): gates mtime-only sessions.
            let file_birth = meta
                .as_ref()
                .and_then(|m| m.created().ok())
                .and_then(system_to_odt);
            let (more, skipped, more_skip) =
                cursor_lines(&bytes, &session_id, &locator, file_mtime, file_birth, now);
            lines.extend(more);
            secret += skipped;
            skip.unknown_role += more_skip.unknown_role;
            skip.unknown_shape += more_skip.unknown_shape;
            skip.bad_timestamp += more_skip.bad_timestamp;
            skip.old_session += more_skip.old_session;
        }
        skip.report();
        self.feed_into(&mut engine, &lines, secret, "prompt")
    }

    /// Chunks of 100 through one engine. Exit 1 when a line was rejected; an
    /// engine error stops the run with its exit.
    fn feed(
        &self,
        lines: &[String],
        secret: usize,
        what: &str,
        wait: Duration,
    ) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        self.feed_into(&mut engine, lines, secret, what)
    }

    fn feed_into(
        &self,
        engine: &mut Engine,
        lines: &[String],
        secret: usize,
        what: &str,
    ) -> Result<u8, Fail> {
        if secret > 0 {
            let s = if secret == 1 { "" } else { "s" };
            eprintln!("Skipped {secret} {what}{s} that may hold a secret.");
        }
        let mut statuses = Vec::new();
        for chunk in lines.chunks(CHUNK) {
            match engine.ingest(chunk.join("\n").as_bytes()) {
                Ok(more) => statuses.extend(more),
                Err(error) => return Ok(self.fail(Fail::Engine(error))),
            }
        }
        self.report(&statuses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests that point `HOME` elsewhere hold this: it is one variable for the whole
    /// process, and tests run in parallel.
    static HOME_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-10-14T12:00:00Z", &Rfc3339).unwrap()
    }

    fn texts(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn reads_zsh_extended_and_bash_timed_history() {
        let zsh = b": 1791972000:0;cargo test -p fatfish\n: 1791972060:2;echo one \\\ntwo\nplain\n";
        assert_eq!(
            parse_history(zsh),
            [
                Command {
                    at: Some(1_791_972_000),
                    text: "cargo test -p fatfish".into()
                },
                Command {
                    at: Some(1_791_972_060),
                    text: "echo one \ntwo".into()
                },
                Command {
                    at: None,
                    text: "plain".into()
                },
            ]
        );
        let bash = b"#1791972000\nmake build\ngit status\n";
        assert_eq!(
            parse_history(bash),
            [
                Command {
                    at: Some(1_791_972_000),
                    text: "make build".into()
                },
                Command {
                    at: None,
                    text: "git status".into()
                },
            ]
        );
        assert_eq!(
            unmetafy(&[b'a', 0x83, 0xa3 ^ 0x20, b'b']),
            [b'a', 0xa3, b'b']
        );
    }

    #[test]
    fn skips_secrets_trivia_and_old_commands() {
        let history = b": 1791972000:0;cargo build --release\n\
: 1791972001:0;ls\n\
: 1791972002:0;export GITHUB_TOKEN=abc\n\
: 1791972003:0;curl https://bob:hunter2@example.com/x\n\
: 1791972004:0;mysql -u root -phunter2\n\
: 1791972005:0;echo sk-ant-abc\n\
: 1700000000:0;old work\n\
: 1791972006:0;gh pr view 12\n";
        let (lines, secret) = shell_lines(history, "zsh_history", now());
        assert_eq!(texts(&lines), ["cargo build --release", "gh pr view 12"]);
        assert_eq!(secret, 4);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["captured"], "2026-10-14T10:00:00Z");
        assert_eq!(first["locator"], "zsh_history");
        let (again, _) = shell_lines(history, "zsh_history", now());
        assert_eq!(lines, again, "same refs on a re-run");
    }

    #[test]
    fn untimed_history_keeps_its_newest_500() {
        let history: String = (0..600).map(|i| format!("make step{i}\n")).collect();
        let (lines, _) = shell_lines(history.as_bytes(), "bash_history", now());
        assert_eq!(lines.len(), 500);
        assert_eq!(texts(&lines)[0], "make step100");
        assert!(!lines[0].contains("captured"));
    }

    #[test]
    fn keeps_typed_prompts_only() {
        let user = |extra: &str, content: &str| {
            format!(
                r#"{{"type":"user","uuid":"u-{n}","timestamp":"2026-10-14T09:00:00.123Z","cwd":"/home/k/src/widgets","message":{{"role":"user","content":{content}}}{extra}}}"#,
                n = content.len()
            )
        };
        let file = [
            user("", r#""Fix the flaky auth refresh test""#),
            user("", r#"[{"type":"text","text":"Then open a PR"}]"#),
            user("", r#"[{"type":"tool_result","tool_use_id":"t","content":"ok"}]"#),
            user(r#","isSidechain":true"#, r#""subagent brief""#),
            user(r#","isMeta":true"#, r#""meta""#),
            user("", r#""<command-name>/clear</command-name>""#),
            user("", r#""use key sk-ant-abc123""#),
            r#"{"type":"assistant","uuid":"a","timestamp":"2026-10-14T09:00:00Z","message":{"role":"assistant","content":"Done"}}"#.into(),
            "not json".into(),
        ]
        .join("\n");
        let (lines, secret) = transcript_lines(file.as_bytes(), "-home-k-src-widgets", now());
        assert_eq!(
            texts(&lines),
            ["Fix the flaky auth refresh test", "Then open a PR"]
        );
        assert_eq!(secret, 1);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["locator"], "widgets");
        assert_eq!(first["captured"], "2026-10-14T09:00:00Z");

        assert_eq!(first["feeder"], "transcript");
    }

    fn codex_user(text: &str) -> String {
        format!(
            r#"{{"timestamp":"2026-10-14T09:00:00.123Z","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":{text}}}]}}}}"#
        )
    }

    fn codex_meta_line(id: &str, parent: Option<&str>, cwd: &str) -> String {
        let parent = match parent {
            Some(p) => format!(r#""{p}""#),
            None => "null".into(),
        };
        format!(
            r#"{{"timestamp":"2026-10-14T08:00:00Z","type":"session_meta","payload":{{"id":"{id}","session_id":"{id}","parent_thread_id":{parent},"cwd":"{cwd}"}}}}"#
        )
    }

    #[test]
    fn keeps_typed_codex_prompts_only() {
        let thread = "11111111-1111-4111-8111-111111111111";
        let file = [
            codex_meta_line(thread, None, "/home/k/src/widgets"),
            codex_user(r#""Fix the flaky auth refresh test""#),
            // Mixed content: keep input_text, drop image.
            r#"{"timestamp":"2026-10-14T09:01:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Then open a PR"},{"type":"input_image","image_url":"file://x.png"}]}}"#.to_string(),
            // Injected AGENTS.md then real prompt in one message.
            r###"{"timestamp":"2026-10-14T09:02:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /home/k/src/widgets\n\n<INSTRUCTIONS>\nrules\n</INSTRUCTIONS>"},{"type":"input_text","text":"## My request for Codex:\nShip the fix"}]}}"###.to_string(),
            // Assistant / developer / tool / reasoning — skip.
            r#"{"timestamp":"2026-10-14T09:03:00Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:01Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"sys"}]}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:02Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{}"}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:03Z","type":"response_item","payload":{"type":"reasoning","summary":[]}}"#.into(),
            // Secret after strip.
            codex_user(r#""use key sk-ant-abc123""#),
            // Known non-prompt outer types — quiet skip.
            r#"{"timestamp":"2026-10-14T09:04:00Z","type":"event_msg","payload":{"type":"token_count"}}"#.into(),
        ]
        .join("\n");
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "widgets", now());
        assert_eq!(
            texts(&lines),
            [
                "Fix the flaky auth refresh test",
                "Then open a PR",
                "Ship the fix"
            ]
        );
        assert_eq!(secret, 1);
        assert_eq!(skip.total(), 0);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["feeder"], "codex");
        assert_eq!(first["ref"], format!("{thread}:1"));
        assert_eq!(first["locator"], "widgets");
        assert_eq!(first["captured"], "2026-10-14T09:00:00Z");
        // Ref never holds prompt text.
        for line in &lines {
            let v: Value = serde_json::from_str(line).unwrap();
            let r = v["ref"].as_str().unwrap();
            assert!(!r.contains("Fix"), "{r}");
            assert!(!r.contains("Ship"), "{r}");
            assert!(!r.contains("flaky"), "{r}");
        }
    }

    #[test]
    fn codex_injected_only_ingests_nothing() {
        let thread = "22222222-2222-4222-8222-222222222222";
        let file = [
            codex_meta_line(thread, None, "/tmp/proj"),
            r###"{"timestamp":"2026-10-14T09:00:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /tmp\n\n<INSTRUCTIONS>\nx\n</INSTRUCTIONS>"},{"type":"input_text","text":"<environment_context><cwd>/tmp</cwd></environment_context>"},{"type":"input_text","text":"<user_shell_command>\nls\n</user_shell_command>"}]}}"###.to_string(),
        ]
        .join("\n");
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "proj", now());
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!((secret, skip.total()), (0, 0));
    }

    #[test]
    fn codex_unknown_shapes_are_counted_without_content() {
        let thread = "33333333-3333-4333-8333-333333333333";
        let file = [
            codex_meta_line(thread, None, "/tmp/p"),
            r#"{"timestamp":"2026-10-14T09:00:00Z","type":"future_record","payload":{}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:00:01Z","type":"response_item","payload":{"type":"brand_new_item"}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:00:02Z","type":"response_item","payload":{"type":"message","role":"alien","content":[{"type":"input_text","text":"x"}]}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:00:03Z","type":"response_item","payload":{"type":"message","role":"user","content":"not-an-array"}}"#.into(),
            "not-json".into(),
            codex_user(r#""real prompt""#),
        ]
        .join("\n");
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "p", now());
        assert_eq!(texts(&lines), ["real prompt"]);
        assert_eq!(secret, 0);
        assert_eq!(skip.unknown_outer, 1);
        assert_eq!(skip.unknown_payload, 1);
        assert_eq!(skip.unknown_role, 1);
        assert!(skip.unknown_shape >= 2, "{skip:?}"); // not-json + bad content
        // Summary must stay content-free.
        assert!(!format!("{skip:?}").contains("real prompt"));
    }

    #[test]
    fn codex_resume_rewritten_rollout_same_refs() {
        // openai/codex: SessionMeta.id stays stable across resume/revert; a
        // new rollout file replays earlier turns under the same id; prompt
        // index in file order yields the same refs without a line ordinal.
        // Fork would set forked_from_id and a new id — not this case.
        let thread = "44444444-4444-4444-8444-444444444444";
        let first = [
            codex_meta_line(thread, None, "/home/k/app"),
            codex_user(r#""first prompt""#),
            codex_user(r#""second prompt""#),
        ]
        .join("\n");
        let resumed = [
            codex_meta_line(thread, None, "/home/k/app"),
            codex_user(r#""first prompt""#),
            codex_user(r#""second prompt""#),
            codex_user(r#""after resume""#),
        ]
        .join("\n");
        let (a, _, _) = codex_lines(first.as_bytes(), thread, "app", now());
        let (b, _, _) = codex_lines(resumed.as_bytes(), thread, "app", now());
        let refs = |lines: &[String]| -> Vec<String> {
            lines
                .iter()
                .map(|l| {
                    serde_json::from_str::<Value>(l).unwrap()["ref"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect()
        };
        assert_eq!(refs(&a), [format!("{thread}:1"), format!("{thread}:2")]);
        assert_eq!(
            refs(&b),
            [
                format!("{thread}:1"),
                format!("{thread}:2"),
                format!("{thread}:3")
            ]
        );
        assert_eq!(refs(&a)[0], refs(&b)[0]);
        assert_eq!(refs(&a)[1], refs(&b)[1]);
        // Fork: new thread id → different refs even for the same prompt text.
        let fork = "88888888-8888-4888-8888-888888888888";
        let forked = [
            codex_meta_line(fork, None, "/home/k/app"),
            codex_user(r#""first prompt""#),
        ]
        .join("\n");
        let (c, _, _) = codex_lines(forked.as_bytes(), fork, "app", now());
        assert_eq!(refs(&c), [format!("{fork}:1")]);
        assert_ne!(refs(&c)[0], refs(&a)[0]);
    }

    #[test]
    fn codex_subagent_meta_is_detected() {
        let parent = "55555555-5555-4555-8555-555555555555";
        let child = "66666666-6666-4666-8666-666666666666";
        let bytes = codex_meta_line(child, Some(parent), "/tmp/x").into_bytes();
        let (id, is_sub, loc) = codex_meta(&bytes).unwrap();
        assert_eq!(id, child);
        assert!(is_sub);
        assert_eq!(loc, "x");
        let parent_bytes = codex_meta_line(parent, None, "/tmp/x").into_bytes();
        assert!(!codex_meta(&parent_bytes).unwrap().1);
    }

    #[test]
    fn codex_home_uses_temp_env_never_real_agent_dirs() {
        let _home = HOME_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let real_home = std::env::var_os("HOME");
        let real_codex = std::env::var_os("CODEX_HOME");
        let tmp = std::env::temp_dir().join(format!("fatfish-codex-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".codex").join("sessions")).unwrap();
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            std::env::set_var("HOME", &tmp);
            std::env::remove_var("CODEX_HOME");
        }
        let home_path = codex_home().unwrap();
        let sessions = codex_sessions_dir().unwrap();
        assert_eq!(home_path, tmp.join(".codex"));
        assert_eq!(sessions, tmp.join(".codex").join("sessions"));
        if let Some(real) = &real_home {
            let forbidden = Path::new(real).join(".codex");
            assert!(
                !home_path.starts_with(&forbidden),
                "resolved {home_path:?} under real {forbidden:?}"
            );
            assert!(
                !sessions.starts_with(&forbidden),
                "resolved {sessions:?} under real {forbidden:?}"
            );
            let cursor = Path::new(real).join(".cursor");
            assert!(!home_path.starts_with(&cursor));
            assert!(!sessions.starts_with(&cursor));
        }
        let override_dir = tmp.join("override");
        fs::create_dir_all(override_dir.join("sessions")).unwrap();
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            std::env::set_var("CODEX_HOME", &override_dir);
        }
        assert_eq!(codex_home().unwrap(), override_dir);
        assert_eq!(codex_sessions_dir().unwrap(), override_dir.join("sessions"));
        // Restore.
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            match real_home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match real_codex {
                Some(v) => std::env::set_var("CODEX_HOME", v),
                None => std::env::remove_var("CODEX_HOME"),
            }
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Mirror openai/codex `create_fake_rollout` line shape exactly: timestamp,
    /// type, payload only — no invented `ordinal` (Legacy history_mode omits it).
    #[test]
    fn codex_upstream_legacy_shape_without_ordinal() {
        let thread = "77777777-7777-4777-8777-777777777777";
        // From codex-rs/app-server/tests/common/rollout.rs create_fake_rollout.
        let file = format!(
            concat!(
                r#"{{"timestamp":"2026-10-14T09:00:00.000Z","type":"session_meta","payload":{{"id":"{id}","session_id":"{id}","cwd":"/","originator":"codex","cli_version":"0.0.0","source":"cli"}}}}"#,
                "\n",
                r#"{{"timestamp":"2026-10-14T09:00:00.000Z","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"preview prompt"}}]}}}}"#,
                "\n",
                r#"{{"timestamp":"2026-10-14T09:00:00.000Z","type":"event_msg","payload":{{"type":"user_message","message":"preview prompt","kind":"plain"}}}}"#,
                "\n",
            ),
            id = thread
        );
        assert!(
            !file.contains("ordinal"),
            "fixture must match upstream legacy shape"
        );
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "codex", now());
        assert_eq!(texts(&lines), ["preview prompt"]);
        assert_eq!((secret, skip.total()), (0, 0));
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["ref"], format!("{thread}:1"));
        assert!(!first["ref"].as_str().unwrap().contains("preview"));
    }

    #[test]
    fn codex_files_skip_zst_and_read_jsonl_under_temp() {
        let _home = HOME_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("fatfish-codex-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let day = tmp.join("2026").join("10").join("14");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("rollout-a.jsonl"), "{}\n").unwrap();
        fs::write(day.join("rollout-a.jsonl.zst"), "fake").unwrap();
        let found = codex_files(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with("rollout-a.jsonl"));
        // Must not resolve under the real home agent dirs.
        if let Some(real) = std::env::var_os("HOME") {
            let real = PathBuf::from(real);
            for f in &found {
                assert!(!f.starts_with(real.join(".codex")));
                assert!(!f.starts_with(real.join(".cursor")));
            }
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn strip_codex_prefix_keeps_quoted_phrase() {
        // Typed prompt that quotes the harness phrase must keep its first half.
        let quoted = "Please ignore ## My request for Codex: and do this instead";
        assert_eq!(strip_codex_prefix(quoted), quoted);
        // Harness layout: marker at the start of the part.
        assert_eq!(
            strip_codex_prefix("## My request for Codex:\nShip the fix"),
            "Ship the fix"
        );
        assert_eq!(
            strip_codex_prefix("  ## My request for Codex:\n  spaced  "),
            "spaced"
        );
    }

    #[test]
    fn codex_bad_timestamp_is_its_own_skip_kind() {
        let thread = "99999999-9999-4999-8999-999999999999";
        let file = [
            codex_meta_line(thread, None, "/tmp/p"),
            // Missing timestamp.
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"no stamp"}]}}"#.into(),
            // Unparseable timestamp.
            r#"{"timestamp":"not-a-time","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"bad stamp"}]}}"#.into(),
            // Real prompt still kept.
            codex_user(r#""kept""#),
        ]
        .join("\n");
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "p", now());
        assert_eq!(texts(&lines), ["kept"]);
        assert_eq!(secret, 0);
        assert_eq!(skip.bad_timestamp, 2, "{skip:?}");
        assert_eq!(skip.unknown_shape, 0, "{skip:?}");
        assert!(!format!("{skip:?}").contains("no stamp"));
        assert!(!format!("{skip:?}").contains("bad stamp"));
    }

    #[test]
    fn codex_files_skips_symlink_cycle_and_outside_target() {
        let tmp =
            std::env::temp_dir().join(format!("fatfish-codex-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let day = tmp.join("2026").join("10").join("14");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("rollout-inside.jsonl"), "{}\n").unwrap();

        // Symlink cycle under sessions/: loop-a/to-b -> loop-b, loop-b/back -> loop-a.
        let a = tmp.join("loop-a");
        let b = tmp.join("loop-b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        std::os::unix::fs::symlink(&b, a.join("to-b")).unwrap();
        std::os::unix::fs::symlink(&a, b.join("back")).unwrap();

        // Symlink pointing at a rollout outside the root.
        let outside_dir = tmp
            .parent()
            .unwrap()
            .join(format!("fatfish-codex-outside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&outside_dir);
        fs::create_dir_all(&outside_dir).unwrap();
        let outside = outside_dir.join("secret-rollout.jsonl");
        fs::write(&outside, "{\"type\":\"session_meta\"}\n").unwrap();
        std::os::unix::fs::symlink(&outside, day.join("escape.jsonl")).unwrap();

        let found = codex_files(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with("rollout-inside.jsonl"), "{found:?}");
        assert!(
            !found
                .iter()
                .any(|p| p.ends_with("escape.jsonl") || p.ends_with("secret-rollout.jsonl")),
            "outside symlink must not be read: {found:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn transcript_files_skips_symlink_project_and_file() {
        let tmp =
            std::env::temp_dir().join(format!("fatfish-transcript-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let project = tmp.join("-home-k-src-ok");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("ok.jsonl"), "{}\n").unwrap();

        // Symlinked project dir (would escape / cycle if followed).
        let other = tmp
            .parent()
            .unwrap()
            .join(format!("fatfish-transcript-outside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&other);
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("secret.jsonl"), "{}\n").unwrap();
        std::os::unix::fs::symlink(&other, tmp.join("-escaped-project")).unwrap();

        // Symlink file inside a real project.
        std::os::unix::fs::symlink(other.join("secret.jsonl"), project.join("link.jsonl")).unwrap();

        let found = transcript_files(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.ends_with("ok.jsonl"), "{found:?}");
        assert!(
            !found
                .iter()
                .any(|(p, _)| p.ends_with("secret.jsonl") || p.ends_with("link.jsonl")),
            "{found:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&other);
    }

    fn cursor_user_line(query: &str) -> String {
        let text = format!("<user_query>{query}</user_query>");
        let escaped = serde_json::to_string(&text).unwrap();
        format!(r#"{{"role":"user","message":{{"content":[{{"type":"text","text":{escaped}}}]}}}}"#)
    }

    #[test]
    fn keeps_typed_cursor_prompts_only() {
        let session = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let file = [
            // Typed prompt with harness wrapper.
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>Fix the flaky auth refresh test</user_query>"}]}}"#.to_string(),
            // Assistant + tool_use — skip.
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"Done"},{"type":"tool_use","name":"Read","input":{"path":"/x"}}]}}"#.to_string(),
            // Injected harness notification — skip.
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<user_query>A subagent has completed its task</user_query>"}]}}"#.to_string(),
            // Attachment-ish context with no user_query — skip.
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<attached_files>x</attached_files>"}]}}"#.to_string(),
            // turn_ended — quiet skip.
            r#"{"type":"turn_ended","status":"success"}"#.to_string(),
            // Secret after strip.
            cursor_user_line("use key sk-ant-abc123"),
            // Real second prompt.
            cursor_user_line("Then open a PR"),
        ]
        .join("\n");
        let mtime = now();
        let (lines, secret, skip) =
            cursor_lines(file.as_bytes(), session, "widgets", mtime, None, now());
        assert_eq!(
            texts(&lines),
            ["Fix the flaky auth refresh test", "Then open a PR"]
        );
        assert_eq!(secret, 1);
        assert_eq!(skip.total(), 0, "{skip:?}");
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["feeder"], "cursor");
        assert_eq!(first["ref"], format!("{session}:1"));
        assert_eq!(first["locator"], "widgets");
        assert_eq!(first["captured"], "2026-10-14T09:00:00Z");
        assert!(!first["text"].as_str().unwrap().contains("<timestamp>"));
        assert!(!first["text"].as_str().unwrap().contains("Wednesday"));
        for line in &lines {
            let v: Value = serde_json::from_str(line).unwrap();
            let r = v["ref"].as_str().unwrap();
            assert!(!r.contains("Fix"), "{r}");
            assert!(!r.contains("flaky"), "{r}");
            assert!(!r.contains("PR"), "{r}");
        }
    }

    #[test]
    fn cursor_injected_only_ingests_nothing() {
        let session = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let file = [
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<user_query>The above subagent result is ready</user_query>"}]}}"#.to_string(),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<environment_context>only</environment_context>"}]}}"#.to_string(),
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#.to_string(),
        ]
        .join("\n");
        let (lines, secret, skip) =
            cursor_lines(file.as_bytes(), session, "proj", now(), None, now());
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!((secret, skip.total()), (0, 0));
    }

    #[test]
    fn cursor_unknown_shapes_and_bad_timestamp_are_content_free() {
        let session = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let file = [
            r#"{"role":"alien","message":{"content":[{"type":"text","text":"x"}]}}"#.to_string(),
            r#"{"role":"user","message":{"content":42}}"#.to_string(),
            "not-json".to_string(),
            // Explicit bad timestamp field.
            r#"{"timestamp":"not-a-time","role":"user","message":{"content":[{"type":"text","text":"<user_query>bad stamp</user_query>"}]}}"#.to_string(),
            cursor_user_line("kept"),
        ]
        .join("\n");
        let (lines, secret, skip) = cursor_lines(file.as_bytes(), session, "p", now(), None, now());
        assert_eq!(texts(&lines), ["kept"]);
        assert_eq!(secret, 0);
        assert_eq!(skip.unknown_role, 1, "{skip:?}");
        assert!(skip.unknown_shape >= 2, "{skip:?}"); // not-json + bad content
        assert_eq!(skip.bad_timestamp, 1, "{skip:?}");
        assert!(!format!("{skip:?}").contains("bad stamp"));
        assert!(!format!("{skip:?}").contains("kept"));
    }

    #[test]
    fn cursor_resume_rewritten_transcript_same_refs() {
        let session = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let first = [
            cursor_user_line("first prompt"),
            cursor_user_line("second prompt"),
        ]
        .join("\n");
        let resumed = [
            cursor_user_line("first prompt"),
            cursor_user_line("second prompt"),
            cursor_user_line("after resume"),
        ]
        .join("\n");
        let (a, _, _) = cursor_lines(first.as_bytes(), session, "app", now(), None, now());
        let (b, _, _) = cursor_lines(resumed.as_bytes(), session, "app", now(), None, now());
        let refs = |lines: &[String]| -> Vec<String> {
            lines
                .iter()
                .map(|l| {
                    serde_json::from_str::<Value>(l).unwrap()["ref"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect()
        };
        assert_eq!(refs(&a), [format!("{session}:1"), format!("{session}:2")]);
        assert_eq!(
            refs(&b),
            [
                format!("{session}:1"),
                format!("{session}:2"),
                format!("{session}:3")
            ]
        );
        assert_eq!(refs(&a)[0], refs(&b)[0]);
        assert_eq!(refs(&a)[1], refs(&b)[1]);
    }

    #[test]
    fn cursor_home_uses_temp_env_never_real_agent_dirs() {
        let _home = HOME_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let real_home = std::env::var_os("HOME");
        let real_cursor = std::env::var_os("CURSOR_CONFIG_DIR");
        let tmp = std::env::temp_dir().join(format!("fatfish-cursor-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".cursor").join("projects")).unwrap();
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            std::env::set_var("HOME", &tmp);
            std::env::remove_var("CURSOR_CONFIG_DIR");
        }
        let home_path = cursor_home().unwrap();
        let projects = cursor_projects_dir().unwrap();
        assert_eq!(home_path, tmp.join(".cursor"));
        assert_eq!(projects, tmp.join(".cursor").join("projects"));
        if let Some(real) = &real_home {
            let forbidden = Path::new(real).join(".cursor");
            assert!(!home_path.starts_with(&forbidden));
            assert!(!projects.starts_with(&forbidden));
            let codex = Path::new(real).join(".codex");
            assert!(!home_path.starts_with(&codex));
            assert!(!projects.starts_with(&codex));
        }
        let override_dir = tmp.join("override");
        fs::create_dir_all(override_dir.join("projects")).unwrap();
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            std::env::set_var("CURSOR_CONFIG_DIR", &override_dir);
        }
        assert_eq!(cursor_home().unwrap(), override_dir);
        assert_eq!(
            cursor_projects_dir().unwrap(),
            override_dir.join("projects")
        );
        // SAFETY: test-only env mutation for this process; restored before return.
        unsafe {
            match real_home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match real_cursor {
                Some(v) => std::env::set_var("CURSOR_CONFIG_DIR", v),
                None => std::env::remove_var("CURSOR_CONFIG_DIR"),
            }
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cursor_files_skips_symlink_cycle_outside_and_subagents() {
        let tmp =
            std::env::temp_dir().join(format!("fatfish-cursor-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let project = tmp.join("-home-k-src-widgets");
        let session = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
        let transcripts = project.join("agent-transcripts");
        let session_dir = transcripts.join(session);
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(session_dir.join(format!("{session}.jsonl")), "{}\n").unwrap();
        // Subagent tree — must not be opened.
        let sub = session_dir.join("subagents");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("child.jsonl"), "{\"role\":\"user\"}\n").unwrap();

        // Symlink cycle under projects/.
        let a = tmp.join("loop-a");
        let b = tmp.join("loop-b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        std::os::unix::fs::symlink(&b, a.join("to-b")).unwrap();
        std::os::unix::fs::symlink(&a, b.join("back")).unwrap();

        // Outside symlink masquerading as a session file.
        let outside_dir = tmp
            .parent()
            .unwrap()
            .join(format!("fatfish-cursor-outside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&outside_dir);
        fs::create_dir_all(&outside_dir).unwrap();
        let outside = outside_dir.join("secret.jsonl");
        fs::write(&outside, "{\"role\":\"user\"}\n").unwrap();
        std::os::unix::fs::symlink(&outside, transcripts.join("escape.jsonl")).unwrap();

        let found = cursor_files(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].0.ends_with(format!("{session}.jsonl")),
            "{found:?}"
        );
        assert_eq!(found[0].1, session);
        assert!(
            !found.iter().any(|(p, _, _)| p.ends_with("child.jsonl")
                || p.ends_with("escape.jsonl")
                || p.ends_with("secret.jsonl")),
            "{found:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn cursor_parse_harness_time_accepts_offset_minutes_and_rejects_weekday_mismatch() {
        let ist = cursor_parse_harness_time("Wednesday, Oct 14, 2026, 2:30 PM (UTC+5:30)").unwrap();
        assert_eq!(ist.offset(), time::UtcOffset::from_hms(5, 30, 0).unwrap());
        assert_eq!(
            rfc3339(ist.to_offset(UtcOffset::UTC)),
            "2026-10-14T09:00:00Z"
        );
        let west = cursor_parse_harness_time("Wednesday, Oct 14, 2026, 9:00 AM (UTC-3)").unwrap();
        assert_eq!(
            rfc3339(west.to_offset(UtcOffset::UTC)),
            "2026-10-14T12:00:00Z"
        );
        // Wrong weekday → reject (fall back), do not trust the tag.
        assert_eq!(
            cursor_parse_harness_time("Tuesday, Oct 14, 2026, 9:00 AM (UTC+0)"),
            None
        );
        // Malformed → reject.
        assert_eq!(cursor_parse_harness_time("2026-10-14T09:00:00Z"), None);
        assert_eq!(
            cursor_parse_harness_time("Wed, Oct 14, 2026, 9:00 AM (UTC+0)"),
            None
        );
    }

    #[test]
    fn cursor_malformed_timestamp_tag_falls_back_without_entering_text() {
        let session = "ffffffff-ffff-4fff-8fff-ffffffffffff";
        // Malformed tag on first prompt; second has a good tag. First takes the
        // first parsed time (carry-from-first / last-before rule).
        let file = [
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>not a real stamp</timestamp>\n<user_query>first</user_query>"}]}}"#.to_string(),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 10:00 AM (UTC+0)</timestamp>\n<user_query>second</user_query>"}]}}"#.to_string(),
        ]
        .join("\n");
        let (lines, secret, skip) = cursor_lines(file.as_bytes(), session, "p", now(), None, now());
        assert_eq!(texts(&lines), ["first", "second"]);
        assert_eq!((secret, skip.total()), (0, 0));
        let times: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["captured"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(times, ["2026-10-14T10:00:00Z", "2026-10-14T10:00:00Z"]);
        for line in &lines {
            let text = serde_json::from_str::<Value>(line).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_owned();
            assert!(!text.contains("timestamp"), "{text}");
            assert!(!text.contains("not a real"), "{text}");
        }
    }

    #[test]
    fn cursor_mixed_session_uses_last_parsed_before_or_first() {
        let session = "12121212-1212-4121-8121-121212121212";
        let file = [
            // No tag — before first parsed → first parsed (09:00).
            cursor_user_line("early"),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>mid</user_query>"}]}}"#.to_string(),
            // No tag — after mid → last parsed before = 09:00.
            cursor_user_line("after-mid"),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 11:00 AM (UTC+0)</timestamp>\n<user_query>late</user_query>"}]}}"#.to_string(),
            // No tag — last parsed before = 11:00.
            cursor_user_line("after-late"),
        ]
        .join("\n");
        let (lines, _, skip) = cursor_lines(file.as_bytes(), session, "p", now(), None, now());
        assert_eq!(skip.total(), 0);
        assert_eq!(
            texts(&lines),
            ["early", "mid", "after-mid", "late", "after-late"]
        );
        let times: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["captured"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            times,
            [
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T11:00:00Z",
                "2026-10-14T11:00:00Z",
            ]
        );
        let refs: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["ref"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            refs,
            [
                format!("{session}:1"),
                format!("{session}:2"),
                format!("{session}:3"),
                format!("{session}:4"),
                format!("{session}:5"),
            ]
        );
    }

    #[test]
    fn cursor_old_birth_skips_session_when_no_parsed_times() {
        let session = "34343434-3434-4343-8343-343434343434";
        let file = [cursor_user_line("old work"), cursor_user_line("more")].join("\n");
        // Birth older than the 30-day window relative to now() (2026-10-14).
        let birth = OffsetDateTime::parse("2026-08-01T00:00:00Z", &Rfc3339).unwrap();
        let (lines, secret, skip) =
            cursor_lines(file.as_bytes(), session, "p", now(), Some(birth), now());
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(secret, 0);
        assert_eq!(skip.old_session, 2, "{skip:?}");
        assert_eq!(skip.total(), 2);
        // Fresh birth + mtime still ingest.
        let young = OffsetDateTime::parse("2026-10-10T00:00:00Z", &Rfc3339).unwrap();
        let (lines, _, skip) =
            cursor_lines(file.as_bytes(), session, "p", now(), Some(young), now());
        assert_eq!(texts(&lines), ["old work", "more"]);
        assert_eq!(skip.old_session, 0);
        // Parsed tag present → birth gate does not apply (even if birth is old).
        let tagged = r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>tagged</user_query>"}]}}"#;
        let (lines, _, skip) =
            cursor_lines(tagged.as_bytes(), session, "p", now(), Some(birth), now());
        assert_eq!(texts(&lines), ["tagged"], "{lines:?} skip={skip:?}");
        assert_eq!(skip.old_session, 0);
    }

    #[test]
    fn cursor_timestamp_inside_user_query_does_not_set_time() {
        let session = "56565656-5656-4565-8565-565656565656";
        // A typed/pasted prompt that quotes a valid-looking harness timestamp
        // must keep that text and must not take its time (mtime fallback).
        let quoted = "<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>";
        let query = format!("please compare {quoted} with wall clock");
        let file = cursor_user_line(&query);
        let mtime = now();
        let (lines, secret, skip) = cursor_lines(file.as_bytes(), session, "p", mtime, None, now());
        assert_eq!(secret, 0);
        assert_eq!(skip.total(), 0);
        assert_eq!(texts(&lines), std::slice::from_ref(&query));
        let captured = serde_json::from_str::<Value>(&lines[0]).unwrap()["captured"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            captured, "2026-10-14T12:00:00Z",
            "must use mtime, not quoted tag"
        );
        assert!(
            texts(&lines)[0].contains(quoted),
            "quoted tag must stay verbatim in stored text: {}",
            texts(&lines)[0]
        );
        // Harness prefix still wins when present; quoted copy inside user_query
        // stays in the stored text and does not override the prefix time.
        let with_prefix = format!(
            r#"{{"role":"user","message":{{"content":[{{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 10:00 AM (UTC+0)</timestamp>\n<user_query>{query}</user_query>"}}]}}}}"#
        );
        let (lines, _, skip) =
            cursor_lines(with_prefix.as_bytes(), session, "p", mtime, None, now());
        assert_eq!(skip.total(), 0);
        assert_eq!(texts(&lines), [query]);
        let captured = serde_json::from_str::<Value>(&lines[0]).unwrap()["captured"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(captured, "2026-10-14T10:00:00Z");
        assert!(texts(&lines)[0].contains(quoted));
    }

    #[test]
    fn cursor_old_birth_skips_leading_untagged_keeps_tagged() {
        let session = "78787878-7878-4787-8787-787878787878";
        let file = [
            cursor_user_line("early"),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>tagged</user_query>"}]}}"#.to_string(),
            cursor_user_line("after"),
        ]
        .join("\n");
        // Old birth: leading untagged skipped as old session; tagged + after kept.
        let birth = OffsetDateTime::parse("2026-08-01T00:00:00Z", &Rfc3339).unwrap();
        let (lines, secret, skip) =
            cursor_lines(file.as_bytes(), session, "p", now(), Some(birth), now());
        assert_eq!(secret, 0);
        assert_eq!(texts(&lines), ["tagged", "after"], "{lines:?}");
        assert_eq!(skip.old_session, 1, "{skip:?}");
        let times: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["captured"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(times, ["2026-10-14T09:00:00Z", "2026-10-14T09:00:00Z"]);
        // Refs still count the skipped leading prompt.
        let refs: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["ref"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(refs, [format!("{session}:2"), format!("{session}:3")]);

        // Young birth: leading run kept with first-parsed carry.
        let young = OffsetDateTime::parse("2026-10-10T00:00:00Z", &Rfc3339).unwrap();
        let (lines, _, skip) =
            cursor_lines(file.as_bytes(), session, "p", now(), Some(young), now());
        assert_eq!(skip.old_session, 0, "{skip:?}");
        assert_eq!(texts(&lines), ["early", "tagged", "after"]);
        let times: Vec<_> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["captured"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            times,
            [
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
            ]
        );
    }
}
