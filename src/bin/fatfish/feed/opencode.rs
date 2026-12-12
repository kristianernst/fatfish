//! Opt-in OpenCode local message collector
//! (`$XDG_DATA_HOME/opencode/storage/message/<session_id>/msg_*.json` paired with
//! `.../storage/part/<msg_id>/prt_*.json`).
//!
//! Routes through `Feeder::Transcript` with refs `opencode:<session_tag>:<msg>` (user)
//! and `opencode:<session_tag>:<msg>:r` (plain-text `OpenCode: ` reply), gated behind
//! `schema_meta['agent_adapters']` containing `"opencode"` (default OFF so upgrading
//! never widens existing consent).

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use serde::Deserialize;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE};
use super::jsonl::{FileStat, lstat_regular};
use super::{
    DAYS, MAX_TEXT, ParseCounts, check_window, clean, cut, format_assistant_reply, home,
    locator_from_cwd, path_tag_hex, push_line, short_hash, utc_second, window_start,
};

pub(super) const ADAPTER_NAME: &str = "opencode";
const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PARTS_PER_MESSAGE: usize = 64;

#[derive(Deserialize)]
struct OpenCodeMessage {
    id: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    role: Option<String>,
    time: Option<OpenCodeTime>,
    path: Option<OpenCodePath>,
    directory: Option<String>,
    content: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct OpenCodeTime {
    created: Option<i64>,
}

#[derive(Deserialize)]
struct OpenCodePath {
    cwd: Option<String>,
    root: Option<String>,
}

#[derive(Deserialize)]
struct OpenCodePart {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    synthetic: Option<bool>,
}

fn timestamp_from_ms(ms: i64) -> Option<OffsetDateTime> {
    let secs = ms.div_euclid(1000);
    OffsetDateTime::from_unix_timestamp(secs).ok()
}

fn read_small_regular(path: &Path) -> Result<(Zeroizing<Vec<u8>>, FileStat), &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "read_failed")?;
    let meta = file.metadata().map_err(|_| "read_failed")?;
    if !meta.file_type().is_file() {
        return Err("read_failed");
    }
    if meta.len() > MAX_JSON_BYTES {
        return Err("too_large");
    }
    let stat = FileStat::from_meta(&meta);
    let mut raw = Zeroizing::new(Vec::new());
    file.take(MAX_JSON_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|_| "read_failed")?;
    if raw.len() as u64 > MAX_JSON_BYTES {
        return Err("too_large");
    }
    Ok((raw, stat))
}

/// Reads plain-text parts from `<storage_root>/part/<msg_id>/prt_*.json`.
fn read_parts_text(msg_path: &Path, msg_id: &str) -> String {
    // `<storage>/message/<session_id>/msg_xxx.json` -> `<storage>/part/<msg_id>/`
    let Some(storage_root) = msg_path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    else {
        return String::new();
    };
    let part_dir = storage_root.join("part").join(msg_id);
    let Ok(meta) = fs::symlink_metadata(&part_dir) else {
        return String::new();
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return String::new();
    }
    let Ok(entries) = fs::read_dir(&part_dir) else {
        return String::new();
    };
    let mut part_files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("prt_") && n.ends_with(".json"))
        })
        .collect();
    part_files.sort();

    let mut out = String::new();
    for p in part_files.into_iter().take(MAX_PARTS_PER_MESSAGE) {
        let Ok((bytes, _)) = read_small_regular(&p) else {
            continue;
        };
        let Ok(part) = serde_json::from_slice::<OpenCodePart>(&bytes) else {
            continue;
        };
        if part.synthetic == Some(true) {
            continue;
        }
        if part.kind.as_deref() != Some("text") {
            continue;
        }
        if let Some(t) = part
            .text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(t);
        }
    }
    out
}

pub(super) struct OpenCodeFileResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub stat: FileStat,
    pub cacheable: bool,
}

pub(super) fn parse_file(
    path: &Path,
    now: OffsetDateTime,
) -> Result<OpenCodeFileResult, &'static str> {
    let (bytes, stat) = read_small_regular(path)?;
    let since = window_start(now);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();

    let Ok(msg) = serde_json::from_slice::<OpenCodeMessage>(&bytes) else {
        counts.rejected += 1;
        return Ok(OpenCodeFileResult {
            lines,
            counts,
            stat,
            cacheable: true,
        });
    };

    let role = msg.role.as_deref().unwrap_or("");
    let is_user = role.eq_ignore_ascii_case("user");
    let is_assistant = role.eq_ignore_ascii_case("assistant");
    if !is_user && !is_assistant {
        return Ok(OpenCodeFileResult {
            lines,
            counts,
            stat,
            cacheable: true,
        });
    }

    let Some(at) = msg
        .time
        .as_ref()
        .and_then(|t| t.created)
        .and_then(timestamp_from_ms)
    else {
        return Ok(OpenCodeFileResult {
            lines,
            counts,
            stat,
            cacheable: true,
        });
    };
    if !check_window(at, since, now, &mut counts) {
        return Ok(OpenCodeFileResult {
            lines,
            counts,
            stat,
            cacheable: true,
        });
    }

    let msg_id = msg.id.as_deref().filter(|s| !s.is_empty());
    let mut raw_text = msg_id
        .map(|id| read_parts_text(path, id))
        .unwrap_or_default();
    if raw_text.is_empty() {
        raw_text = msg
            .content
            .as_deref()
            .or(msg.text.as_deref())
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
    }
    if raw_text.is_empty() {
        // Parts may arrive shortly after the message envelope on an active turn.
        let recent = (now - at) < time::Duration::minutes(5);
        return Ok(OpenCodeFileResult {
            lines,
            counts,
            stat,
            cacheable: !recent,
        });
    }

    let session_tag = msg
        .session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| short_hash(&[s]))
        .unwrap_or_else(|| path_tag_hex(path));
    let msg_key = msg_id
        .map(|id| short_hash(&[id]))
        .unwrap_or_else(|| path_tag_hex(path));
    let cwd = msg
        .path
        .as_ref()
        .and_then(|p| p.cwd.as_deref().or(p.root.as_deref()))
        .or(msg.directory.as_deref());
    let locator = locator_from_cwd(cwd, "opencode");

    let (body, reference) = if is_user {
        let cleaned = clean(cut(raw_text.trim(), MAX_TEXT));
        if cleaned.is_empty() {
            return Ok(OpenCodeFileResult {
                lines,
                counts,
                stat,
                cacheable: true,
            });
        }
        (cleaned, format!("opencode:{session_tag}:{msg_key}"))
    } else {
        let Some(reply) = format_assistant_reply("OpenCode", &raw_text) else {
            return Ok(OpenCodeFileResult {
                lines,
                counts,
                stat,
                cacheable: true,
            });
        };
        (reply, format!("opencode:{session_tag}:{msg_key}:r"))
    };

    push_line(
        &mut lines,
        &mut counts,
        Line::with_captured(
            Feeder::Transcript,
            Zeroizing::new(body),
            Some(cut(&reference, 200)),
            Some(&locator),
            Some(utc_second(at)),
        ),
    );

    Ok(OpenCodeFileResult {
        lines,
        counts,
        stat,
        cacheable: true,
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

fn default_storage_root() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("opencode/storage"));
        }
    }
    Some(home()?.join(".local/share/opencode/storage"))
}

pub(super) fn discover_files(sweep_start: SystemTime) -> Vec<(PathBuf, FileStat)> {
    let Some(storage) = default_storage_root() else {
        return Vec::new();
    };
    discover_files_under(&storage, sweep_start)
}

fn discover_files_under(storage_root: &Path, sweep_start: SystemTime) -> Vec<(PathBuf, FileStat)> {
    let cutoff_sec = sweep_start
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .map(|s| s.saturating_sub((DAYS + 1) * 86_400))
        .unwrap_or(i64::MIN);
    let msg_root = storage_root.join("message");
    let Ok(rm) = fs::symlink_metadata(&msg_root) else {
        return Vec::new();
    };
    if rm.file_type().is_symlink() || !rm.is_dir() {
        return Vec::new();
    }
    let Ok(sessions) = fs::read_dir(&msg_root) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for session in sessions.flatten() {
        let session_path = session.path();
        let Ok(sm) = fs::symlink_metadata(&session_path) else {
            continue;
        };
        if sm.file_type().is_symlink() || !sm.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&session_path) else {
            continue;
        };
        for entry in files.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if !name_s.starts_with("msg_") || !name_s.ends_with(".json") {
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
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use time::format_description::well_known::Rfc3339;

    use super::*;

    #[test]
    fn parses_opencode_messages_with_parts_and_skips_tools_reasoning_and_secrets() {
        let root = std::env::temp_dir().join(format!("fatfish-opencode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let msg_dir = root.join("message/ses_01");
        let u_parts = root.join("part/msg_u1");
        let a_parts = root.join("part/msg_a1");
        fs::create_dir_all(&msg_dir).unwrap();
        fs::create_dir_all(&u_parts).unwrap();
        fs::create_dir_all(&a_parts).unwrap();

        let now = OffsetDateTime::parse("2026-10-08T12:00:00Z", &Rfc3339).unwrap();
        let ts_ms = (now.unix_timestamp() - 120) * 1000;

        let u_msg = msg_dir.join("msg_u1.json");
        fs::write(
            &u_msg,
            format!(
                r#"{{"id":"msg_u1","sessionID":"ses_01","role":"user","time":{{"created":{ts_ms}}},"path":{{"cwd":"/Users/dev/fatfish"}}}}"#
            ),
        )
        .unwrap();
        fs::write(
            u_parts.join("prt_01.json"),
            r#"{"type":"text","text":"Explain the FTS5 tokenizer config."}"#,
        )
        .unwrap();

        let a_msg = msg_dir.join("msg_a1.json");
        fs::write(
            &a_msg,
            format!(
                r#"{{"id":"msg_a1","sessionID":"ses_01","role":"assistant","time":{{"created":{ts_ms}}},"directory":"/Users/dev/fatfish"}}"#
            ),
        )
        .unwrap();
        fs::write(
            a_parts.join("prt_01.json"),
            r#"{"type":"reasoning","text":"hidden chain of thought"}"#,
        )
        .unwrap();
        fs::write(
            a_parts.join("prt_02.json"),
            r#"{"type":"tool","text":"tool output"}"#,
        )
        .unwrap();
        fs::write(
            a_parts.join("prt_03.json"),
            r#"{"type":"text","text":"It uses unicode61 with prefix indexes."}"#,
        )
        .unwrap();

        let found = discover_files_under(&root, SystemTime::now());
        assert_eq!(found.len(), 2);

        let u_res = parse_file(&u_msg, now).unwrap();
        assert_eq!(u_res.lines.len(), 1);
        assert_eq!(u_res.lines[0].text(), "Explain the FTS5 tokenizer config.");
        assert_eq!(u_res.lines[0].locator(), Some("fatfish"));
        assert!(!u_res.lines[0].reference().unwrap().ends_with(":r"));

        let a_res = parse_file(&a_msg, now).unwrap();
        assert_eq!(a_res.lines.len(), 1);
        assert_eq!(
            a_res.lines[0].text(),
            "OpenCode: It uses unicode61 with prefix indexes."
        );
        assert!(a_res.lines[0].reference().unwrap().ends_with(":r"));

        let _ = fs::remove_dir_all(&root);
    }
}
