//! Opt-in Gemini CLI session collector (`~/.gemini/tmp/*/chats/session-*.json`
//! and `~/.gemini/history/*/chats/session-*.json`).
//!
//! Routes through `Feeder::Transcript` with refs `gemini:<session_tag>:<msg>` (user)
//! and `gemini:<session_tag>:<msg>:r` (plain-text `Gemini: ` reply), gated behind
//! `schema_meta['agent_adapters']` containing `"gemini"` (default OFF so upgrading
//! never widens existing consent).

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use serde::Deserialize;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE};
use super::jsonl::{FileStat, lstat_regular};
use super::{
    DAYS, MAX_TEXT, ParseCounts, check_window, clean, cut, format_assistant_reply, home,
    path_tag_hex, push_line, short_hash, utc_second, window_start,
};

pub(super) const ADAPTER_NAME: &str = "gemini";
const MAX_SESSION_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct GeminiSession {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "projectHash")]
    project_hash: Option<String>,
    #[serde(rename = "startTime")]
    start_time: Option<String>,
    #[serde(default)]
    messages: Vec<GeminiMessage>,
}

#[derive(Deserialize)]
struct GeminiMessage {
    id: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    content: Option<Value>,
}

fn extract_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.trim().to_owned(),
        Value::Array(parts) => {
            let mut joined = String::new();
            for part in parts {
                let piece = match part {
                    Value::String(s) => Some(s.as_str()),
                    Value::Object(map) => {
                        // Skip function calls/responses and internal thoughts.
                        if map.contains_key("functionCall")
                            || map.contains_key("functionResponse")
                            || map.get("thought").and_then(Value::as_bool) == Some(true)
                        {
                            None
                        } else {
                            map.get("text").and_then(Value::as_str)
                        }
                    }
                    _ => None,
                };
                if let Some(t) = piece.map(str::trim).filter(|s| !s.is_empty()) {
                    if !joined.is_empty() {
                        joined.push('\n');
                    }
                    joined.push_str(t);
                }
            }
            joined
        }
        Value::Object(map) => map
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned(),
        _ => String::new(),
    }
}

pub(super) fn parse_bytes(
    bytes: &[u8],
    path_tag: &str,
    now: OffsetDateTime,
) -> (Vec<Line>, ParseCounts) {
    let since = window_start(now);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();

    let Ok(session) = serde_json::from_slice::<GeminiSession>(bytes) else {
        counts.rejected += 1;
        return (lines, counts);
    };

    let session_tag = session
        .session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| short_hash(&[s]))
        .unwrap_or_else(|| path_tag.to_owned());
    let fallback_at = session
        .start_time
        .as_deref()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok());
    let locator = session
        .project_hash
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|h| format!("gemini-{}", cut(h, 8)));

    for (idx, msg) in session.messages.iter().enumerate() {
        let Some(kind) = msg.kind.as_deref() else {
            continue;
        };
        let is_user = kind.eq_ignore_ascii_case("user");
        let is_assistant =
            kind.eq_ignore_ascii_case("gemini") || kind.eq_ignore_ascii_case("model");
        if !is_user && !is_assistant {
            continue;
        }
        let Some(content) = msg.content.as_ref() else {
            continue;
        };
        let raw_text = extract_text(content);
        if raw_text.is_empty() {
            continue;
        }
        let Some(at) = msg
            .timestamp
            .as_deref()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .or(fallback_at)
        else {
            continue;
        };
        if !check_window(at, since, now, &mut counts) {
            continue;
        }

        let msg_key = msg
            .id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|id| short_hash(&[id]))
            .unwrap_or_else(|| format!("m{}", idx + 1));

        let (body, reference) = if is_user {
            let cleaned = clean(cut(raw_text.trim(), MAX_TEXT));
            if cleaned.is_empty() {
                continue;
            }
            (cleaned, format!("gemini:{session_tag}:{msg_key}"))
        } else {
            let Some(reply) = format_assistant_reply("Gemini", &raw_text) else {
                continue;
            };
            (reply, format!("gemini:{session_tag}:{msg_key}:r"))
        };

        push_line(
            &mut lines,
            &mut counts,
            Line::with_captured(
                Feeder::Transcript,
                Zeroizing::new(body),
                Some(cut(&reference, 200)),
                locator.as_deref(),
                Some(utc_second(at)),
            ),
        );
    }

    (lines, counts)
}

pub(super) struct GeminiFileResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub stat: FileStat,
}

pub(super) fn parse_file(
    path: &Path,
    now: OffsetDateTime,
) -> Result<GeminiFileResult, &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "read_failed")?;
    let meta = file.metadata().map_err(|_| "read_failed")?;
    if !meta.file_type().is_file() {
        return Err("read_failed");
    }
    if meta.len() > MAX_SESSION_BYTES {
        return Err("too_large");
    }
    let stat = FileStat::from_meta(&meta);
    let mut raw = Zeroizing::new(Vec::new());
    file.take(MAX_SESSION_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|_| "read_failed")?;
    if raw.len() as u64 > MAX_SESSION_BYTES {
        return Err("too_large");
    }
    let tag = path_tag_hex(path);
    let (lines, counts) = parse_bytes(&raw, &tag, now);
    Ok(GeminiFileResult {
        lines,
        counts,
        stat,
    })
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    counts: &ParseCounts,
) -> CacheEntry {
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(stat),
        offset: 0,
        counter: 0,
        flags: if counts.saw_future { FLAG_FUTURE } else { 0 },
        tail_tag: [0u8; 8],
    }
}

pub(super) fn discover_files(sweep_start: SystemTime) -> Vec<(PathBuf, FileStat)> {
    let Some(home_dir) = home() else {
        return Vec::new();
    };
    discover_files_under(&home_dir.join(".gemini"), sweep_start)
}

fn discover_files_under(gemini_root: &Path, sweep_start: SystemTime) -> Vec<(PathBuf, FileStat)> {
    let cutoff_sec = sweep_start
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .map(|s| s.saturating_sub((DAYS + 1) * 86_400))
        .unwrap_or(i64::MIN);
    let mut out = Vec::new();

    for sub in ["tmp", "history"] {
        let base = gemini_root.join(sub);
        let Ok(base_meta) = fs::symlink_metadata(&base) else {
            continue;
        };
        if base_meta.file_type().is_symlink() || !base_meta.is_dir() {
            continue;
        }
        let Ok(projects) = fs::read_dir(&base) else {
            continue;
        };
        for proj in projects.flatten() {
            let proj_path = proj.path();
            let Ok(pm) = fs::symlink_metadata(&proj_path) else {
                continue;
            };
            if pm.file_type().is_symlink() || !pm.is_dir() {
                continue;
            }
            let chats_dir = proj_path.join("chats");
            let Ok(cm) = fs::symlink_metadata(&chats_dir) else {
                continue;
            };
            if cm.file_type().is_symlink() || !cm.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&chats_dir) else {
                continue;
            };
            for entry in files.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name_s = name.to_string_lossy();
                if !name_s.starts_with("session-") || !name_s.ends_with(".json") {
                    continue;
                }
                let Some(stat) = lstat_regular(&path) else {
                    continue;
                };
                if stat.mtime_sec < cutoff_sec {
                    continue;
                }
                out.push((path, stat));
            }
        }
    }

    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gemini_user_and_assistant_turns_skipping_tools_and_secrets() {
        let now = OffsetDateTime::parse("2026-10-08T12:00:00Z", &Rfc3339).unwrap();
        let secret = format!("{}{}", "ghp_", "0123456789abcdefABCDEF");
        let payload = format!(
            r#"{{
              "sessionId": "sess-1",
              "projectHash": "abcdef1234567890",
              "startTime": "2026-10-08T10:00:00Z",
              "messages": [
                {{
                  "id": "u1",
                  "timestamp": "2026-10-08T10:01:00Z",
                  "type": "user",
                  "content": "Why did the SQLCipher check fail?"
                }},
                {{
                  "id": "g1",
                  "timestamp": "2026-10-08T10:01:12Z",
                  "type": "gemini",
                  "content": [
                    {{"thought": true, "text": "internal scratchpad"}},
                    {{"functionCall": {{"name": "read_file"}}}},
                    {{"text": "The linked library missed cipher_version verification."}}
                  ]
                }},
                {{
                  "id": "u2",
                  "timestamp": "2026-10-08T10:02:00Z",
                  "type": "user",
                  "content": "export TOKEN={secret}"
                }},
                {{
                  "id": "old",
                  "timestamp": "2026-08-01T10:00:00Z",
                  "type": "user",
                  "content": "expired prompt"
                }}
              ]
            }}"#
        );

        let (lines, counts) = parse_bytes(payload.as_bytes(), "tag1", now);
        assert_eq!(lines.len(), 2);
        assert_eq!(counts.secrets, 1);
        assert_eq!(lines[0].text(), "Why did the SQLCipher check fail?");
        assert!(lines[0].reference().unwrap().starts_with("gemini:"));
        assert!(!lines[0].reference().unwrap().ends_with(":r"));
        assert_eq!(
            lines[1].text(),
            "Gemini: The linked library missed cipher_version verification."
        );
        assert!(lines[1].reference().unwrap().ends_with(":r"));
        assert_eq!(lines[0].locator(), Some("gemini-abcdef12"));
    }

    #[test]
    fn discover_refuses_symlinks_and_finds_session_files() {
        let root = std::env::temp_dir().join(format!("fatfish-gemini-disc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let chats = root.join("tmp/proj1/chats");
        fs::create_dir_all(&chats).unwrap();
        let real = chats.join("session-001.json");
        fs::write(&real, "{}").unwrap();
        fs::write(chats.join("other.json"), "{}").unwrap();
        let outside = root.join("outside.json");
        fs::write(&outside, "{}").unwrap();
        std::os::unix::fs::symlink(&outside, chats.join("session-link.json")).unwrap();

        let found = discover_files_under(&root, SystemTime::now());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, real);

        let _ = fs::remove_dir_all(&root);
    }
}
