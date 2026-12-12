//! `fatfish feed-transcripts`: Claude Code transcript feeder.

use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE, FLAG_PARTIAL, SLOT_CLAUDE};
use super::jsonl::{
    DirListingCache, FileStat, JsonlReader, StreamOutcome, list_dir, lstat_regular,
    open_regular_nofollow,
};
use super::{
    DAYS, MAX_TEXT, OptBool, OptStr, ParseCounts, check_window, clean, cut, format_assistant_reply,
    home, locator_from_cwd, push_line, utc_second, window_start,
};
use crate::{Cli, Fail};

/// Fast O(1) skip for JSONL lines opening with `"type"` outside `"user"` / `"assistant"`,
/// avoiding scanning `progress` / `summary` / `system` / `file-history-snapshot` payloads.
fn starts_with_skippable_type(raw: &[u8]) -> bool {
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
    let kind = &rest[..end];
    kind != b"user" && kind != b"assistant"
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ClaudeRole {
    Other,
    User,
    Assistant,
}

enum ClaudeContent<'de> {
    Invalid,
    Str(Cow<'de, str>),
    Blocks {
        texts: Vec<Cow<'de, str>>,
        saw_non_text: bool,
    },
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
                let mut is_non_text = false;
                let mut text: Option<Cow<'de, str>> = None;
                while let Some(key) = map.next_key::<BlockField>()? {
                    match key {
                        BlockField::Type => {
                            let s = map.next_value::<OptStr<'de>>()?.0;
                            if s.as_deref() == Some("text") {
                                is_text = true;
                            } else {
                                // Non-text block (tool_result, tool_use, thinking, image):
                                // stream past payload fields with zero allocations.
                                is_non_text = true;
                                text = None;
                            }
                        }
                        BlockField::Text => {
                            if is_non_text {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                text = map.next_value::<OptStr<'de>>()?.0;
                            }
                        }
                        BlockField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                if is_text && !is_non_text {
                    Ok(ClaudeBlock::Text(text))
                } else {
                    Ok(ClaudeBlock::NotText)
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
                let mut saw_non_text = false;
                while let Some(block) = seq.next_element::<ClaudeBlock<'de>>()? {
                    match block {
                        ClaudeBlock::Text(Some(text)) => texts.push(text),
                        ClaudeBlock::Text(None) => {}
                        ClaudeBlock::NotText => {
                            saw_non_text = true;
                        }
                    }
                }
                Ok(ClaudeContent::Blocks {
                    texts,
                    saw_non_text,
                })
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
    role: ClaudeRole,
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
                let mut role = ClaudeRole::Other;
                let mut uuid = None;
                let mut timestamp = None;
                let mut cwd = None;
                let mut content = ClaudeContent::Invalid;
                while let Some(key) = map.next_key::<EntryField>()? {
                    match key {
                        EntryField::Type => {
                            let s = map.next_value::<OptStr<'de>>()?.0;
                            match s.as_deref() {
                                Some("user") => role = ClaudeRole::User,
                                Some("assistant") => role = ClaudeRole::Assistant,
                                _ => {
                                    // Non-conversation record (progress, summary, system):
                                    // abort before touching giant payload tails.
                                    return Err(de::Error::custom("skip"));
                                }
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
                            // Tool result lines are never conversation text; abort before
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
                    role,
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

/// One human prompt or Claude plain-text reply from a Claude Code transcript line.
/// Tool results, thinking blocks, tool_use inputs, subagent turns, slash-command
/// echoes and compact summaries are skipped.
fn conversation_turn(entry: &ClaudeEntry<'_>) -> Option<String> {
    if entry.role == ClaudeRole::Other {
        return None;
    }
    let joined: Cow<'_, str> = match &entry.content {
        ClaudeContent::Str(text) => Cow::Borrowed(text.as_ref()),
        ClaudeContent::Blocks {
            texts,
            saw_non_text,
        } => {
            // User lines with tool_result or non-text blocks are tool echoes, not typed prompts.
            if entry.role == ClaudeRole::User && *saw_non_text {
                return None;
            }
            match texts.as_slice() {
                [] => return None,
                [one] => Cow::Borrowed(one.as_ref()),
                many => Cow::Owned(many.join("\n")),
            }
        }
        ClaudeContent::Invalid => return None,
    };
    let text = joined.trim();
    if text.is_empty()
        || text.starts_with('<')
        || text.starts_with("[Request interrupted")
        || text == "No response requested."
    {
        return None;
    }
    match entry.role {
        ClaudeRole::User => Some(clean(cut(text, MAX_TEXT))),
        ClaudeRole::Assistant => format_assistant_reply("Claude", text),
        ClaudeRole::Other => None,
    }
}

fn parse_claude_line(
    raw: &[u8],
    fallback: &str,
    last_cwd: &mut Option<String>,
    since: OffsetDateTime,
    now: OffsetDateTime,
    lines: &mut Vec<Line>,
    counts: &mut ParseCounts,
) {
    if raw.is_empty() || starts_with_skippable_type(raw) {
        return;
    }
    let Ok(entry) = serde_json::from_slice::<ClaudeEntry<'_>>(raw) else {
        return;
    };
    if let Some(cwd) = entry.cwd.as_deref()
        && !cwd.is_empty()
    {
        *last_cwd = Some(cwd.to_owned());
    }
    let Some(text) = conversation_turn(&entry) else {
        return;
    };
    let Some(uuid) = entry.uuid.as_deref() else {
        return;
    };
    let Some(at) = entry
        .timestamp
        .as_deref()
        .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
    else {
        return;
    };
    if !check_window(at, since, now, counts) {
        return;
    }
    let effective_cwd = entry.cwd.as_deref().or(last_cwd.as_deref());
    let locator = locator_from_cwd(effective_cwd, fallback);
    let captured = utc_second(at);
    push_line(
        lines,
        counts,
        Line::with_captured(
            Feeder::Transcript,
            Zeroizing::new(text),
            Some(cut(uuid, 200)),
            (!locator.is_empty()).then_some(locator.as_str()),
            Some(captured),
        ),
    );
}

pub(super) struct ClaudeStreamResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub outcome: StreamOutcome,
}

/// Streams a single Claude Code transcript file from `start_offset` over `reader`'s
/// reused 256 KiB buffer without ever loading the whole file into RAM.
pub(super) fn parse_file(
    reader: &mut JsonlReader,
    file: &mut File,
    stat: &FileStat,
    fallback: &str,
    start_offset: u64,
    now: OffsetDateTime,
    deadline: Option<Instant>,
) -> std::io::Result<ClaudeStreamResult> {
    let since = window_start(now);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
    let mut last_cwd: Option<String> = None;
    let outcome = reader.stream_file(file, stat.size, start_offset, deadline, false, |raw| {
        parse_claude_line(
            raw,
            fallback,
            &mut last_cwd,
            since,
            now,
            &mut lines,
            &mut counts,
        );
        ControlFlow::Continue(())
    })?;
    Ok(ClaudeStreamResult {
        lines,
        counts,
        outcome,
    })
}

/// Ingest lines for one in-memory transcript slice (unit tests).
#[cfg(test)]
fn transcript_lines(bytes: &[u8], fallback: &str, now: OffsetDateTime) -> (Vec<Line>, usize) {
    let since = window_start(now);
    let mut reader = JsonlReader::new();
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
    let mut last_cwd: Option<String> = None;
    let _ = reader.stream_reader(
        std::io::Cursor::new(bytes),
        0,
        Some(bytes.len() as u64),
        None,
        true,
        |raw| {
            parse_claude_line(
                raw,
                fallback,
                &mut last_cwd,
                since,
                now,
                &mut lines,
                &mut counts,
            );
            ControlFlow::Continue(())
        },
    );
    (lines, counts.secrets)
}

/// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
pub(super) fn default_root() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir).join("projects")),
        None => Some(home()?.join(".claude").join("projects")),
    }
}

/// `*.jsonl` one level under each project folder, changed in the last 30 days.
/// Subagent transcripts sit deeper and are left out. Refuses all symlinks via `lstat`.
pub(super) fn discover_files(
    root: &Path,
    mut dir_cache: Option<&mut DirListingCache>,
    sweep_start: SystemTime,
    use_dir_cache: bool,
) -> Vec<(PathBuf, FileStat, String)> {
    let since = sweep_start
        .checked_sub(Duration::from_secs(DAYS as u64 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut files = Vec::new();
    let Some(projects) = list_dir(root, dir_cache.as_deref_mut(), sweep_start, use_dir_cache)
    else {
        return files;
    };
    for project in projects.iter() {
        if !project.is_dir {
            continue;
        }
        let name = clean(&project.name.to_string_lossy());
        let project_path = root.join(&project.name);
        let Some(entries) = list_dir(
            &project_path,
            dir_cache.as_deref_mut(),
            sweep_start,
            use_dir_cache,
        ) else {
            continue;
        };
        for entry in entries.iter() {
            if !entry.is_file {
                continue;
            }
            let path = project_path.join(&entry.name);
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            let Some(stat) = lstat_regular(&path) else {
                continue;
            };
            if stat.modified_since(since) {
                files.push((path, stat, name.clone()));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[cfg(test)]
fn transcript_files(root: &Path) -> Vec<(PathBuf, String)> {
    discover_files(root, None, SystemTime::now(), false)
        .into_iter()
        .map(|(p, _, project)| (p, project))
        .collect()
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    file: &File,
    result: &ClaudeStreamResult,
    prior_flags: u32,
) -> CacheEntry {
    let mut flags = prior_flags & FLAG_FUTURE;
    if result.counts.saw_future {
        flags |= FLAG_FUTURE;
    }
    if result.outcome.hit_deadline {
        flags |= FLAG_PARTIAL;
    }
    let effective_stat = if result.outcome.consumed_offset > stat.size {
        file.metadata()
            .map(|m| FileStat::from_meta(&m))
            .unwrap_or(*stat)
    } else {
        *stat
    };
    let tail_tag = key
        .tail_tag_file(file, result.outcome.consumed_offset)
        .unwrap_or([0u8; 8]);
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(&effective_stat),
        offset: result.outcome.consumed_offset,
        counter: 0,
        flags,
        tail_tag,
    }
}

impl Cli {
    pub(crate) fn feed_transcripts(&self, wait: Duration) -> Result<u8, Fail> {
        self.feed_dir(
            Feeder::Transcript,
            "feed-transcripts",
            "No Claude Code transcripts found. Pass the folder, for example ~/.claude/projects",
            wait,
            |arg| match arg {
                None => default_root(),
                Some(dir) => Some(PathBuf::from(dir)),
            },
            |root, now, sweep_start, cache, key| {
                let mut reader = JsonlReader::new();
                let mut lines = Vec::new();
                let mut counts = ParseCounts::default();
                let mut updates = Vec::new();
                for (path, stat, project) in discover_files(root, None, sweep_start, false) {
                    let path_tag = key.map(|k| k.path_tag(SLOT_CLAUDE, &path));
                    let stat_tag = key.map(|k| k.stat_tag(&stat));
                    if let (Some(c), Some(pt), Some(st)) = (cache, path_tag, stat_tag)
                        && c.is_clean(&pt, &st, &stat, sweep_start)
                    {
                        continue;
                    }
                    let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                        continue;
                    };
                    let (start_offset, prior_flags) = match (cache, key, path_tag) {
                        (Some(c), Some(k), Some(pt)) => c
                            .tail_resume(&pt, &open_stat, &file, k)
                            .map_or((0, 0), |(off, _, fl)| (off, fl)),
                        _ => (0, 0),
                    };
                    let Ok(res) = parse_file(
                        &mut reader,
                        &mut file,
                        &open_stat,
                        &project,
                        start_offset,
                        now,
                        None,
                    ) else {
                        continue;
                    };
                    if let (Some(k), Some(pt)) = (key, path_tag) {
                        updates.push(build_cache_entry(
                            k,
                            pt,
                            &open_stat,
                            &file,
                            &res,
                            prior_flags,
                        ));
                    }
                    lines.extend(res.lines);
                    counts.add(res.counts);
                }
                (lines, counts, updates)
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::feed::rfc3339;
    use crate::feed::test_support::{now, texts};

    #[test]
    fn keeps_typed_prompts_and_assistant_text_replies() {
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
            r#"{"type":"assistant","uuid":"a-1","timestamp":"2026-10-14T09:00:10Z","cwd":"/home/k/src/widgets","message":{"role":"assistant","content":[{"type":"thinking","thinking":"internal"},{"type":"text","text":"Fixed the race in refresh_token and opened PR #42."},{"type":"tool_use","id":"t1","name":"Bash","input":{"cmd":"ls"}}]}}"#.into(),
            // Assistant with only thinking/tool_use (no text) -> skipped.
            r#"{"type":"assistant","uuid":"a-2","timestamp":"2026-10-14T09:00:12Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hidden"},{"type":"tool_use","id":"t2","name":"Read","input":{"path":"/tmp/x"}}]}}"#.into(),
            // Sidechain assistant reply -> skipped.
            r#"{"type":"assistant","isSidechain":true,"uuid":"a-3","timestamp":"2026-10-14T09:00:13Z","message":{"role":"assistant","content":"subagent answer"}}"#.into(),
            // Assistant reply with secret -> rejected by secret scanner.
            r#"{"type":"assistant","uuid":"a-sec","timestamp":"2026-10-14T09:00:14Z","message":{"role":"assistant","content":"Found token ghp_abc123456789"}}"#.into(),
            "not json".into(),
        ]
        .join("\n");
        let (lines, secret) = transcript_lines(file.as_bytes(), "-home-k-src-widgets", now());
        assert_eq!(
            texts(&lines),
            [
                "Fix the flaky auth refresh test",
                "Then open a PR",
                "Claude: Fixed the race in refresh_token and opened PR #42.",
            ]
        );
        assert_eq!(secret, 2);
        assert_eq!(lines[0].locator(), Some("widgets"));
        assert_eq!(lines[2].reference(), Some("a-1"));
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
    fn streaming_parser_caps_assistant_text_and_skips_giant_tool_and_thinking_lines() {
        let blob = "x".repeat(300 * 1024);
        let file = [
            // First user prompt.
            r#"{"type":"user","uuid":"u-1","timestamp":"2026-10-14T09:00:00Z","cwd":"/home/k/src/app","message":{"role":"user","content":"First prompt"}}"#.to_owned(),
            // 300 KiB assistant line with plain text -> capped cleanly to MAX_ASSISTANT_TEXT.
            format!(
                r#"{{"type":"assistant","uuid":"a-1","timestamp":"2026-10-14T09:01:00Z","cwd":"/home/k/src/app","message":{{"role":"assistant","content":[{{"type":"text","text":"{blob}"}}]}}}}"#
            ),
            // 300 KiB assistant line with only thinking + tool_use -> skipped completely.
            format!(
                r#"{{"parentUuid":"u-1","isSidechain":false,"type":"assistant","uuid":"a-2","timestamp":"2026-10-14T09:01:30Z","message":{{"role":"assistant","content":[{{"type":"thinking","thinking":"{blob}"}},{{"type":"tool_use","id":"t1","input":{{"data":"{blob}"}}}}]}}}}"#
            ),
            // 300 KiB progress line -> O(1) prefix skipped.
            format!(
                r#"{{"type":"progress","uuid":"p-1","timestamp":"2026-10-14T09:01:45Z","data":"{blob}"}}"#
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
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text(), "First prompt");
        assert!(lines[1].text().starts_with("Claude: xxx"));
        assert_eq!(lines[1].text().len(), crate::feed::MAX_ASSISTANT_TEXT);
        assert_eq!(lines[2].text(), "Second\nprompt\npart two");
        assert_eq!(secret, 1);
        assert_eq!(lines[0].reference(), Some("u-1"));
        assert_eq!(lines[1].reference(), Some("a-1"));
        assert_eq!(lines[2].reference(), Some("u-2"));
        assert_eq!(lines[2].locator(), Some("app"));
    }
}
