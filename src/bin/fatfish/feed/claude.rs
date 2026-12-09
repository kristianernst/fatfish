//! `fatfish feed-transcripts`: Claude Code transcript feeder.

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use super::{DAYS, MAX_TEXT, OptBool, OptStr, SkipCounts, clean, cut, home, utc_second};
use crate::{Cli, Fail};

/// Fast O(1) skip for JSONL lines opening with `"type": "<non-user>"` (unescaped),
/// avoiding even scanning giant `assistant` / `progress` / `summary` tails.
/// Safe because `claude.rs` tracks no skip counts and ignores invalid JSON and
/// non-user records identically.
fn starts_with_non_user_type(raw: &[u8]) -> bool {
    let s = raw.trim_ascii_start();
    let Some(s) = s.strip_prefix(b"{") else {
        return false;
    };
    let s = s.trim_ascii_start();
    let Some(s) = s.strip_prefix(b"\"type\"") else {
        return false;
    };
    let s = s.trim_ascii_start();
    let Some(s) = s.strip_prefix(b":") else {
        return false;
    };
    let s = s.trim_ascii_start();
    let Some(rest) = s.strip_prefix(b"\"") else {
        return false;
    };
    let Some(end) = rest.iter().position(|&b| b == b'"' || b == b'\\') else {
        return false;
    };
    if rest[end] == b'\\' {
        return false;
    }
    &rest[..end] != b"user"
}

enum ClaudeContent<'de> {
    Invalid,
    Str(Cow<'de, str>),
    Blocks(Vec<Cow<'de, str>>),
}

enum ClaudeBlock<'de> {
    NotText,
    Text(Option<Cow<'de, str>>),
}

impl<'de> Deserialize<'de> for ClaudeBlock<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum BlockField {
            Type,
            Text,
            Other,
        }
        impl<'de> Deserialize<'de> for BlockField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = BlockField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("block field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => BlockField::Type,
                            "text" => BlockField::Text,
                            _ => BlockField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct BlockVisitor;
        impl<'de> Visitor<'de> for BlockVisitor {
            type Value = ClaudeBlock<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("content block")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut is_text = false;
                let mut text: Option<Cow<'de, str>> = None;
                while let Some(key) = map.next_key::<BlockField>()? {
                    match key {
                        BlockField::Type => {
                            let s = map.next_value::<OptStr<'de>>()?.0;
                            if s.as_deref() == Some("text") {
                                is_text = true;
                            } else {
                                // Non-text block (tool_result, tool_use, thinking, image):
                                // abort immediately without scanning giant payloads.
                                return Err(de::Error::custom("skip"));
                            }
                        }
                        BlockField::Text => {
                            text = map.next_value::<OptStr<'de>>()?.0;
                        }
                        BlockField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                if is_text {
                    Ok(ClaudeBlock::Text(text))
                } else {
                    Err(de::Error::custom("skip"))
                }
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeBlock::NotText)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(ClaudeBlock::NotText)
            }
        }
        deserializer.deserialize_any(BlockVisitor)
    }
}

impl<'de> Deserialize<'de> for ClaudeContent<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor;
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = ClaudeContent<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("message content")
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Str(Cow::Borrowed(v)))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Str(Cow::Owned(v.to_owned())))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Str(Cow::Owned(v)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut texts = Vec::new();
                while let Some(block) = seq.next_element::<ClaudeBlock<'de>>()? {
                    match block {
                        ClaudeBlock::Text(Some(text)) => texts.push(text),
                        ClaudeBlock::Text(None) => {}
                        ClaudeBlock::NotText => {
                            while seq.next_element::<IgnoredAny>()?.is_some() {}
                            return Ok(ClaudeContent::Invalid);
                        }
                    }
                }
                Ok(ClaudeContent::Blocks(texts))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeContent::Invalid)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(ClaudeContent::Invalid)
            }
        }
        deserializer.deserialize_any(ContentVisitor)
    }
}

struct ClaudeMessage<'de>(ClaudeContent<'de>);

impl<'de> Deserialize<'de> for ClaudeMessage<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum MsgField {
            Content,
            Other,
        }
        impl<'de> Deserialize<'de> for MsgField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = MsgField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("message field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(if v == "content" {
                            MsgField::Content
                        } else {
                            MsgField::Other
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct MsgVisitor;
        impl<'de> Visitor<'de> for MsgVisitor {
            type Value = ClaudeMessage<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("message object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut content = ClaudeContent::Invalid;
                while let Some(key) = map.next_key::<MsgField>()? {
                    match key {
                        MsgField::Content => content = map.next_value::<ClaudeContent<'de>>()?,
                        MsgField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(ClaudeMessage(content))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(ClaudeMessage(ClaudeContent::Invalid))
            }
        }
        deserializer.deserialize_any(MsgVisitor)
    }
}

struct ClaudeEntry<'de> {
    is_user: bool,
    uuid: Option<Cow<'de, str>>,
    timestamp: Option<Cow<'de, str>>,
    cwd: Option<Cow<'de, str>>,
    content: ClaudeContent<'de>,
}

impl<'de> Deserialize<'de> for ClaudeEntry<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum EntryField {
            Type,
            IsSidechain,
            IsMeta,
            IsCompactSummary,
            ToolUseResult,
            Uuid,
            Timestamp,
            Cwd,
            Message,
            Other,
        }
        impl<'de> Deserialize<'de> for EntryField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = EntryField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("transcript field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => EntryField::Type,
                            "isSidechain" => EntryField::IsSidechain,
                            "isMeta" => EntryField::IsMeta,
                            "isCompactSummary" => EntryField::IsCompactSummary,
                            "toolUseResult" => EntryField::ToolUseResult,
                            "uuid" => EntryField::Uuid,
                            "timestamp" => EntryField::Timestamp,
                            "cwd" => EntryField::Cwd,
                            "message" => EntryField::Message,
                            _ => EntryField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct EntryVisitor;
        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = ClaudeEntry<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("transcript record object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut is_user = false;
                let mut uuid = None;
                let mut timestamp = None;
                let mut cwd = None;
                let mut content = ClaudeContent::Invalid;
                while let Some(key) = map.next_key::<EntryField>()? {
                    match key {
                        EntryField::Type => {
                            let s = map.next_value::<OptStr<'de>>()?.0;
                            if s.as_deref() == Some("user") {
                                is_user = true;
                            } else {
                                // Non-user record (assistant, progress, summary, system):
                                // abort before touching giant `message` tails.
                                return Err(de::Error::custom("skip"));
                            }
                        }
                        EntryField::IsSidechain
                        | EntryField::IsMeta
                        | EntryField::IsCompactSummary => {
                            if map.next_value::<OptBool>()?.0 {
                                return Err(de::Error::custom("skip"));
                            }
                        }
                        EntryField::ToolUseResult => {
                            // Tool result lines are never typed prompts; abort before
                            // scanning giant `toolUseResult` or `message` values.
                            return Err(de::Error::custom("skip"));
                        }
                        EntryField::Uuid => uuid = map.next_value::<OptStr<'de>>()?.0,
                        EntryField::Timestamp => timestamp = map.next_value::<OptStr<'de>>()?.0,
                        EntryField::Cwd => cwd = map.next_value::<OptStr<'de>>()?.0,
                        EntryField::Message => content = map.next_value::<ClaudeMessage<'de>>()?.0,
                        EntryField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(ClaudeEntry {
                    is_user,
                    uuid,
                    timestamp,
                    cwd,
                    content,
                })
            }
        }
        deserializer.deserialize_map(EntryVisitor)
    }
}

/// The prompt a person typed, from one Claude Code transcript line. Tool
/// results, subagent turns, slash-command echoes and compact summaries are
/// not prompts.
fn prompt(entry: &ClaudeEntry<'_>) -> Option<String> {
    if !entry.is_user {
        return None;
    }
    let joined: Cow<'_, str> = match &entry.content {
        ClaudeContent::Str(text) => Cow::Borrowed(text.as_ref()),
        ClaudeContent::Blocks(blocks) => match blocks.as_slice() {
            [] => return None,
            [one] => Cow::Borrowed(one.as_ref()),
            many => Cow::Owned(many.join("\n")),
        },
        ClaudeContent::Invalid => return None,
    };
    let text = joined.trim();
    if text.is_empty() || text.starts_with('<') || text.starts_with("[Request interrupted") {
        return None;
    }
    Some(clean(cut(text, MAX_TEXT)))
}

/// Ingest lines for one transcript file, and how many prompts were skipped as
/// likely secrets. `fallback` names the project when a line has no `cwd`.
fn transcript_lines(bytes: &[u8], fallback: &str, now: OffsetDateTime) -> (Vec<Line>, usize) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for raw in bytes.split(|b| *b == b'\n') {
        if raw.is_empty() || starts_with_non_user_type(raw) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<ClaudeEntry<'_>>(raw) else {
            continue;
        };
        let Some(text) = prompt(&entry) else {
            continue;
        };
        let Some(uuid) = entry.uuid.as_deref() else {
            continue;
        };
        let Some(at) = entry
            .timestamp
            .as_deref()
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        let locator = entry
            .cwd
            .as_deref()
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        let captured = utc_second(at);
        match Line::with_captured(
            Feeder::Transcript,
            Zeroizing::new(text),
            Some(cut(uuid, 200)),
            (!locator.is_empty()).then_some(locator.as_str()),
            Some(captured),
        ) {
            Ok(line) => lines.push(line),
            Err(reject) if reject.code == "secret_detected" => secret += 1,
            Err(_) => {}
        }
    }
    (lines, secret)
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

impl Cli {
    pub(crate) fn feed_transcripts(&self, wait: Duration) -> Result<u8, Fail> {
        self.feed_dir(
            Feeder::Transcript,
            "feed-transcripts",
            "No Claude Code transcripts found. Pass the folder, for example ~/.claude/projects",
            wait,
            |arg| match arg {
                None => transcripts_dir(),
                Some(dir) => Some(PathBuf::from(dir)),
            },
            |root, now| {
                let (mut lines, mut secret) = (Vec::new(), 0);
                for (file, project) in transcript_files(root) {
                    let Ok(bytes) = fs::read(&file) else {
                        continue;
                    };
                    let (more, skipped) = transcript_lines(&bytes, &project, now);
                    lines.extend(more);
                    secret += skipped;
                }
                (lines, secret, SkipCounts::default())
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::rfc3339;
    use crate::feed::test_support::{now, texts};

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
        assert_eq!(lines[0].locator(), Some("widgets"));
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T09:00:00Z"
        );
        assert_eq!(lines[0].feeder(), Feeder::Transcript);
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

    #[test]
    fn streaming_parser_skips_giant_assistant_and_tool_result_lines() {
        let blob = "x".repeat(300 * 1024);
        let file = [
            // First user prompt.
            r#"{"type":"user","uuid":"u-1","timestamp":"2026-10-14T09:00:00Z","cwd":"/home/k/src/app","message":{"role":"user","content":"First prompt"}}"#.to_owned(),
            // 300 KiB assistant line with `"type"` first (fast prefix skip).
            format!(
                r#"{{"type":"assistant","uuid":"a-1","timestamp":"2026-10-14T09:01:00Z","message":{{"role":"assistant","content":[{{"type":"text","text":"{blob}"}}]}}}}"#
            ),
            // 300 KiB assistant line with `"parentUuid"` before `"type"` (streaming visitor skip).
            format!(
                r#"{{"parentUuid":"u-1","isSidechain":false,"type":"assistant","uuid":"a-2","timestamp":"2026-10-14T09:01:30Z","message":{{"role":"assistant","content":[{{"type":"thinking","thinking":"{blob}"}},{{"type":"tool_use","id":"t1","input":{{"data":"{blob}"}}}}]}}}}"#
            ),
            // 300 KiB user tool_result block (no toolUseResult field).
            format!(
                r#"{{"type":"user","uuid":"tr-1","timestamp":"2026-10-14T09:02:00Z","cwd":"/home/k/src/app","message":{{"role":"user","content":[{{"tool_use_id":"t1","type":"tool_result","content":"{blob}"}}]}}}}"#
            ),
            // 300 KiB toolUseResult appearing AFTER message (and null toolUseResult).
            format!(
                r#"{{"type":"user","uuid":"tr-2","timestamp":"2026-10-14T09:02:30Z","message":{{"role":"user","content":"should be dropped"}},"toolUseResult":{{"stdout":"{blob}"}}}}"#
            ),
            r#"{"type":"user","uuid":"tr-3","timestamp":"2026-10-14T09:02:40Z","toolUseResult":null,"message":{"role":"user","content":"null toolUseResult also dropped"}}"#.to_owned(),
            // Secret prompt.
            r#"{"type":"user","uuid":"u-sec","timestamp":"2026-10-14T09:03:00Z","cwd":"/home/k/src/app","message":{"role":"user","content":"token ghp_abc123456789"}}"#.to_owned(),
            // Final multi-block user prompt with escaped newline.
            r#"{"type":"user","uuid":"u-2","timestamp":"2026-10-14T09:04:00Z","cwd":"/home/k/src/app","message":{"role":"user","content":[{"type":"text","text":"Second\nprompt"},{"type":"text","text":"part two"}]}}"#.to_owned(),
        ]
        .join("\n");
        let (lines, secret) = transcript_lines(file.as_bytes(), "fallback", now());
        assert_eq!(texts(&lines), ["First prompt", "Second\nprompt\npart two"]);
        assert_eq!(secret, 1);
        assert_eq!(lines[0].reference(), Some("u-1"));
        assert_eq!(lines[1].reference(), Some("u-2"));
        assert_eq!(lines[1].locator(), Some("app"));
    }
}
