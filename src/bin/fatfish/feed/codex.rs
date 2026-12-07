//! `fatfish feed-codex`: Codex CLI rollout feeder.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::looks_secret;
use fatfish::ids::Feeder;
use serde_json::{Value, json};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use super::{DAYS, FeedGate, MAX_TEXT, clean, cut, home, rfc3339};
use crate::{Cli, Fail};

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
                "locator": locator, "captured": rfc3339(at.to_offset(UtcOffset::UTC))})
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

impl Cli {
    pub(crate) fn feed_codex(&self, wait: Duration) -> Result<u8, Fail> {
        match self.args.words.as_slice() {
            [] | [_] => {}
            _ => {
                return Err(Fail::Usage(
                    "feed-codex takes at most one folder. See fatfish feed-codex --help".into(),
                ));
            }
        };
        let mut engine = match self.open_admitted_feed(Feeder::Codex, wait)? {
            FeedGate::Ready(engine) => engine,
            FeedGate::Done(code) => return Ok(code),
        };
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::test_support::{HOME_ENV, now, texts};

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
}
