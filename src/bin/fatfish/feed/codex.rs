//! `fatfish feed-codex`: Codex CLI rollout feeder.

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

#[cfg(test)]
use super::SkipCounts;
use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE, FLAG_PARTIAL, SLOT_CODEX};
use super::jsonl::{
    DirListingCache, FileStat, JsonlReader, StreamOutcome, list_dir, lstat_regular,
    open_regular_nofollow,
};
use super::{
    DAYS, MAX_TEXT, NonNull, OptStr, ParseCounts, check_window, clean, cut, format_assistant_reply,
    home, locator_from_cwd, push_line, rfc3339, short_hash, utc_second, window_start,
};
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

enum OuterKind {
    Missing,
    InvalidType,
    ResponseItem,
    KnownOther,
    Unknown,
}

enum PayloadKind {
    MissingOrNonStr,
    Message,
    KnownSkip,
    Unknown,
}

enum RoleKind {
    MissingOrNonStr,
    User,
    Assistant,
    KnownSkip,
    Unknown,
}

enum CodexPart<'de> {
    Invalid,
    Ignore,
    InputText(Cow<'de, str>),
    OutputText(Cow<'de, str>),
}

impl<'de> Deserialize<'de> for CodexPart<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum PartField {
            Type,
            Text,
            Other,
        }
        impl<'de> Deserialize<'de> for PartField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = PartField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("content part field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => PartField::Type,
                            "text" => PartField::Text,
                            _ => PartField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct PartVisitor;
        impl<'de> Visitor<'de> for PartVisitor {
            type Value = CodexPart<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("content part object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                enum PartKind {
                    Unseen,
                    NonStr,
                    InputText,
                    OutputText,
                    Other,
                }
                let mut kind = PartKind::Unseen;
                let mut text: Option<Cow<'de, str>> = None;
                while let Some(key) = map.next_key::<PartField>()? {
                    match key {
                        PartField::Type => match map.next_value::<OptStr<'de>>()?.0.as_deref() {
                            Some("input_text") => kind = PartKind::InputText,
                            Some("output_text") => kind = PartKind::OutputText,
                            Some(_) => {
                                kind = PartKind::Other;
                                text = None;
                            }
                            None => {
                                kind = PartKind::NonStr;
                                text = None;
                            }
                        },
                        PartField::Text => {
                            if matches!(kind, PartKind::NonStr | PartKind::Other) {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                text = map.next_value::<OptStr<'de>>()?.0;
                            }
                        }
                        PartField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                match kind {
                    PartKind::InputText => match text {
                        Some(text) => Ok(CodexPart::InputText(text)),
                        None => Ok(CodexPart::Invalid),
                    },
                    PartKind::OutputText => match text {
                        Some(text) => Ok(CodexPart::OutputText(text)),
                        None => Ok(CodexPart::Invalid),
                    },
                    PartKind::Other => Ok(CodexPart::Ignore),
                    PartKind::Unseen | PartKind::NonStr => Ok(CodexPart::Invalid),
                }
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexPart::Invalid)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CodexPart::Invalid)
            }
        }
        deserializer.deserialize_any(PartVisitor)
    }
}

enum CodexContent<'de> {
    Missing,
    InvalidShape,
    Parts {
        inputs: Vec<Cow<'de, str>>,
        outputs: Vec<Cow<'de, str>>,
    },
}

impl<'de> Deserialize<'de> for CodexContent<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor;
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = CodexContent<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("message content array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut inputs = Vec::new();
                let mut outputs = Vec::new();
                while let Some(part) = seq.next_element::<CodexPart<'de>>()? {
                    match part {
                        CodexPart::Ignore => {}
                        CodexPart::Invalid => {
                            while seq.next_element::<IgnoredAny>()?.is_some() {}
                            return Ok(CodexContent::InvalidShape);
                        }
                        CodexPart::InputText(text) => {
                            if injected_context(&text) {
                                continue;
                            }
                            match text {
                                Cow::Borrowed(s) => {
                                    let stripped = strip_codex_prefix(s);
                                    if !stripped.is_empty() {
                                        inputs.push(Cow::Borrowed(stripped));
                                    }
                                }
                                Cow::Owned(s) => {
                                    let stripped = strip_codex_prefix(&s);
                                    if !stripped.is_empty() {
                                        inputs.push(Cow::Owned(stripped.to_owned()));
                                    }
                                }
                            }
                        }
                        CodexPart::OutputText(text) => {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                match text {
                                    Cow::Borrowed(s) => outputs.push(Cow::Borrowed(s.trim())),
                                    Cow::Owned(s) => outputs.push(Cow::Owned(s.trim().to_owned())),
                                }
                            }
                        }
                    }
                }
                Ok(CodexContent::Parts { inputs, outputs })
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexContent::InvalidShape)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(CodexContent::InvalidShape)
            }
        }
        deserializer.deserialize_any(ContentVisitor)
    }
}

enum CodexPayload<'de> {
    NotObject,
    Object {
        kind: PayloadKind,
        role: RoleKind,
        content: CodexContent<'de>,
    },
}

impl<'de> Deserialize<'de> for CodexPayload<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum PayloadField {
            Type,
            Role,
            Content,
            Other,
        }
        impl<'de> Deserialize<'de> for PayloadField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = PayloadField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("payload field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => PayloadField::Type,
                            "role" => PayloadField::Role,
                            "content" => PayloadField::Content,
                            _ => PayloadField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct PayloadVisitor;
        impl<'de> Visitor<'de> for PayloadVisitor {
            type Value = CodexPayload<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("response_item payload")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut kind = PayloadKind::MissingOrNonStr;
                let mut role = RoleKind::MissingOrNonStr;
                let mut content = CodexContent::Missing;
                while let Some(key) = map.next_key::<PayloadField>()? {
                    let skip_rest = matches!(kind, PayloadKind::KnownSkip | PayloadKind::Unknown);
                    match key {
                        PayloadField::Type => {
                            kind = match map.next_value::<OptStr<'de>>()?.0.as_deref() {
                                Some("message") => PayloadKind::Message,
                                Some(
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
                                    | "compaction",
                                ) => PayloadKind::KnownSkip,
                                Some(_) => PayloadKind::Unknown,
                                None => PayloadKind::MissingOrNonStr,
                            };
                        }
                        PayloadField::Role => {
                            if skip_rest {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                role = match map.next_value::<OptStr<'de>>()?.0.as_deref() {
                                    Some("user") => RoleKind::User,
                                    Some("assistant") => RoleKind::Assistant,
                                    Some("developer" | "system" | "tool") => RoleKind::KnownSkip,
                                    Some(_) => RoleKind::Unknown,
                                    None => RoleKind::MissingOrNonStr,
                                };
                            }
                        }
                        PayloadField::Content => {
                            if skip_rest || matches!(role, RoleKind::KnownSkip | RoleKind::Unknown)
                            {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                content = map.next_value::<CodexContent<'de>>()?;
                            }
                        }
                        PayloadField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(CodexPayload::Object {
                    kind,
                    role,
                    content,
                })
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CodexPayload::NotObject)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CodexPayload::NotObject)
            }
        }
        deserializer.deserialize_any(PayloadVisitor)
    }
}

struct CodexLine<'de> {
    outer: OuterKind,
    payload: Option<CodexPayload<'de>>,
    timestamp: Option<Cow<'de, str>>,
}

impl<'de> Deserialize<'de> for CodexLine<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum OuterField {
            Type,
            Payload,
            Timestamp,
            Other,
        }
        impl<'de> Deserialize<'de> for OuterField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = OuterField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("rollout field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => OuterField::Type,
                            "payload" => OuterField::Payload,
                            "timestamp" => OuterField::Timestamp,
                            _ => OuterField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct OuterVisitor;
        impl<'de> Visitor<'de> for OuterVisitor {
            type Value = CodexLine<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("rollout record object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut outer = OuterKind::Missing;
                let mut payload = None;
                let mut timestamp = None;
                while let Some(key) = map.next_key::<OuterField>()? {
                    let skip_non_response = matches!(
                        outer,
                        OuterKind::KnownOther | OuterKind::Unknown | OuterKind::InvalidType
                    );
                    match key {
                        OuterField::Type => {
                            outer = match map.next_value::<OptStr<'de>>()?.0.as_deref() {
                                Some("response_item") => OuterKind::ResponseItem,
                                Some(s) if CODEX_OUTER.contains(&s) => OuterKind::KnownOther,
                                Some(_) => OuterKind::Unknown,
                                None => OuterKind::InvalidType,
                            };
                        }
                        OuterField::Payload => {
                            if skip_non_response {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                payload = Some(map.next_value::<CodexPayload<'de>>()?);
                            }
                        }
                        OuterField::Timestamp => {
                            if skip_non_response {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                timestamp = map.next_value::<OptStr<'de>>()?.0;
                            }
                        }
                        OuterField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(CodexLine {
                    outer,
                    payload,
                    timestamp,
                })
            }
        }
        deserializer.deserialize_map(OuterVisitor)
    }
}

enum CodexPromptOutcome {
    UserPrompt(String),
    AssistantReply(String),
    SkipQuiet,
    UnknownPayload,
    UnknownRole,
    UnknownShape,
}

/// Classify a `response_item` payload into a user prompt, Codex plain-text reply,
/// quiet skip, or exact `SkipCounts` bucket without allocating a DOM tree.
fn codex_prompt(payload: CodexPayload<'_>) -> CodexPromptOutcome {
    let CodexPayload::Object {
        kind,
        role,
        content,
    } = payload
    else {
        return CodexPromptOutcome::UnknownShape;
    };
    match kind {
        PayloadKind::Message => {}
        PayloadKind::KnownSkip => return CodexPromptOutcome::SkipQuiet,
        PayloadKind::Unknown => return CodexPromptOutcome::UnknownPayload,
        PayloadKind::MissingOrNonStr => return CodexPromptOutcome::UnknownShape,
    }
    let is_assistant = match role {
        RoleKind::User => false,
        RoleKind::Assistant => true,
        RoleKind::KnownSkip => return CodexPromptOutcome::SkipQuiet,
        RoleKind::Unknown => return CodexPromptOutcome::UnknownRole,
        RoleKind::MissingOrNonStr => return CodexPromptOutcome::UnknownShape,
    };
    let CodexContent::Parts { inputs, outputs } = content else {
        return CodexPromptOutcome::UnknownShape;
    };
    let slice = if is_assistant { &outputs } else { &inputs };
    let joined: Cow<'_, str> = match slice.as_slice() {
        [] => return CodexPromptOutcome::SkipQuiet,
        [one] => Cow::Borrowed(one.as_ref()),
        many => Cow::Owned(many.join("\n")),
    };
    let text = joined.trim();
    if text.is_empty() {
        return CodexPromptOutcome::SkipQuiet;
    }
    if is_assistant {
        match format_assistant_reply("Codex", text) {
            Some(reply) => CodexPromptOutcome::AssistantReply(reply),
            None => CodexPromptOutcome::SkipQuiet,
        }
    } else {
        CodexPromptOutcome::UserPrompt(clean(cut(text, MAX_TEXT)))
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_codex_line(
    raw: &[u8],
    thread_id: &str,
    locator: Option<&str>,
    since: OffsetDateTime,
    now: OffsetDateTime,
    prompt_n: &mut u64,
    lines: &mut Vec<Line>,
    counts: &mut ParseCounts,
) {
    if raw.iter().all(|b| b.is_ascii_whitespace()) {
        return;
    }
    let Ok(entry) = serde_json::from_slice::<CodexLine<'_>>(raw) else {
        counts.skip.unknown_shape += 1;
        return;
    };
    match entry.outer {
        OuterKind::ResponseItem => {}
        OuterKind::KnownOther => return,
        OuterKind::Unknown => {
            counts.skip.unknown_outer += 1;
            return;
        }
        OuterKind::Missing | OuterKind::InvalidType => {
            counts.skip.unknown_shape += 1;
            return;
        }
    }
    let Some(payload) = entry.payload else {
        counts.skip.unknown_shape += 1;
        return;
    };
    let (text, is_assistant) = match codex_prompt(payload) {
        CodexPromptOutcome::UserPrompt(text) => (text, false),
        CodexPromptOutcome::AssistantReply(text) => (text, true),
        CodexPromptOutcome::SkipQuiet => return,
        CodexPromptOutcome::UnknownPayload => {
            counts.skip.unknown_payload += 1;
            return;
        }
        CodexPromptOutcome::UnknownRole => {
            counts.skip.unknown_role += 1;
            return;
        }
        CodexPromptOutcome::UnknownShape => {
            counts.skip.unknown_shape += 1;
            return;
        }
    };
    // Advance user ordinal only on human prompts so existing refs and resumable
    // `feed-stat.v1` counters stay fixed as prompts age out.
    if !is_assistant {
        *prompt_n += 1;
    }
    let Some(at) = entry
        .timestamp
        .as_deref()
        .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
    else {
        counts.skip.bad_timestamp += 1;
        return;
    };
    if !check_window(at, since, now, counts) {
        return;
    }
    let captured = utc_second(at);
    let raw_ref = if is_assistant {
        let stamp = rfc3339(captured);
        format!("{thread_id}:a:{}", short_hash(&[&stamp, &text]))
    } else {
        format!("{thread_id}:{}", *prompt_n)
    };
    push_line(
        lines,
        counts,
        Line::with_captured(
            Feeder::Codex,
            Zeroizing::new(text),
            Some(cut(&raw_ref, 200)),
            locator,
            Some(captured),
        ),
    );
}

#[cfg(test)]
fn codex_lines(
    bytes: &[u8],
    thread_id: &str,
    locator: &str,
    now: OffsetDateTime,
) -> (Vec<Line>, usize, SkipCounts) {
    let since = window_start(now);
    let mut reader = JsonlReader::new();
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
    let mut prompt_n: u64 = 0;
    let locator = (!locator.is_empty()).then_some(locator);
    let _ = reader.stream_reader(
        std::io::Cursor::new(bytes),
        0,
        Some(bytes.len() as u64),
        None,
        true,
        |raw| {
            parse_codex_line(
                raw,
                thread_id,
                locator,
                since,
                now,
                &mut prompt_n,
                &mut lines,
                &mut counts,
            );
            ControlFlow::Continue(())
        },
    );
    (lines, counts.secrets, counts.skip)
}

/// `$CODEX_HOME`, else `~/.codex`. Tests point both at a temp dir.
fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home()?.join(".codex")),
    }
}

pub(super) fn default_root() -> Option<PathBuf> {
    Some(codex_home()?.join("sessions"))
}

#[cfg(test)]
fn codex_sessions_dir() -> Option<PathBuf> {
    default_root()
}

struct CodexMetaPayload<'de> {
    id_present: bool,
    id: Option<Cow<'de, str>>,
    session_id: Option<Cow<'de, str>>,
    is_sub: bool,
    cwd: Option<Cow<'de, str>>,
}

impl<'de> Deserialize<'de> for CodexMetaPayload<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum MetaPayloadField {
            Id,
            SessionId,
            ParentThreadId,
            Cwd,
            Other,
        }
        impl<'de> Deserialize<'de> for MetaPayloadField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = MetaPayloadField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("session_meta payload field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "id" => MetaPayloadField::Id,
                            "session_id" => MetaPayloadField::SessionId,
                            "parent_thread_id" => MetaPayloadField::ParentThreadId,
                            "cwd" => MetaPayloadField::Cwd,
                            _ => MetaPayloadField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct MetaPayloadVisitor;
        impl<'de> Visitor<'de> for MetaPayloadVisitor {
            type Value = CodexMetaPayload<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("session_meta payload object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = CodexMetaPayload {
                    id_present: false,
                    id: None,
                    session_id: None,
                    is_sub: false,
                    cwd: None,
                };
                while let Some(key) = map.next_key::<MetaPayloadField>()? {
                    match key {
                        MetaPayloadField::Id => {
                            out.id_present = true;
                            out.id = map.next_value::<OptStr<'de>>()?.0;
                        }
                        MetaPayloadField::SessionId => {
                            out.session_id = map.next_value::<OptStr<'de>>()?.0;
                        }
                        MetaPayloadField::ParentThreadId => {
                            out.is_sub = map.next_value::<NonNull>()?.0;
                        }
                        MetaPayloadField::Cwd => {
                            out.cwd = map.next_value::<OptStr<'de>>()?.0;
                        }
                        MetaPayloadField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(out)
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CodexMetaPayload {
                    id_present: false,
                    id: None,
                    session_id: None,
                    is_sub: false,
                    cwd: None,
                })
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                self.visit_bool(false)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                self.visit_bool(false)
            }
        }
        deserializer.deserialize_any(MetaPayloadVisitor)
    }
}

struct CodexMetaLine<'de> {
    is_session_meta: bool,
    payload: Option<CodexMetaPayload<'de>>,
}

impl<'de> Deserialize<'de> for CodexMetaLine<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum MetaLineField {
            Type,
            Payload,
            Other,
        }
        impl<'de> Deserialize<'de> for MetaLineField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = MetaLineField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("rollout line field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => MetaLineField::Type,
                            "payload" => MetaLineField::Payload,
                            _ => MetaLineField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct MetaLineVisitor;
        impl<'de> Visitor<'de> for MetaLineVisitor {
            type Value = CodexMetaLine<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("rollout line object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut is_session_meta: Option<bool> = None;
                let mut payload = None;
                while let Some(key) = map.next_key::<MetaLineField>()? {
                    match key {
                        MetaLineField::Type => {
                            let is_meta = map.next_value::<OptStr<'de>>()?.0.as_deref()
                                == Some("session_meta");
                            is_session_meta = Some(is_meta);
                            if !is_meta {
                                payload = None;
                            }
                        }
                        MetaLineField::Payload => {
                            if is_session_meta == Some(false) {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                payload = Some(map.next_value::<CodexMetaPayload<'de>>()?);
                            }
                        }
                        MetaLineField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(CodexMetaLine {
                    is_session_meta: is_session_meta == Some(true),
                    payload,
                })
            }
        }
        deserializer.deserialize_map(MetaLineVisitor)
    }
}

fn parse_meta_line(raw: &[u8]) -> Option<(String, bool, String)> {
    let entry = serde_json::from_slice::<CodexMetaLine<'_>>(raw).ok()?;
    if !entry.is_session_meta {
        return None;
    }
    let payload = entry.payload?;
    let id = if payload.id_present {
        payload.id?
    } else {
        payload.session_id?
    };
    let locator = locator_from_cwd(payload.cwd.as_deref(), "codex");
    Some((id.into_owned(), payload.is_sub, locator))
}

#[cfg(test)]
fn codex_meta(bytes: &[u8]) -> Option<(String, bool, String)> {
    let mut reader = JsonlReader::new();
    let mut found = None;
    let _ = reader.stream_reader(
        std::io::Cursor::new(bytes),
        0,
        Some(bytes.len() as u64),
        None,
        true,
        |raw| {
            if let Some(meta) = parse_meta_line(raw) {
                found = Some(meta);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        },
    );
    found
}

pub(super) struct CodexStreamResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub outcome: StreamOutcome,
    pub prompt_counter: u32,
}

/// Streams a Codex rollout file over `reader`'s reused 256 KiB buffer.
///
/// Peeks `session_meta` from offset 0 (normally line 1, stopping immediately),
/// skips sub-agent rollouts, then resumes from `start_offset` with prompt ordinal
/// `start_counter` so tailing appends never re-read earlier turns.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_file(
    reader: &mut JsonlReader,
    file: &mut File,
    stat: &FileStat,
    start_offset: u64,
    start_counter: u32,
    now: OffsetDateTime,
    deadline: Option<Instant>,
) -> std::io::Result<CodexStreamResult> {
    let mut meta = None;
    let mut lines_before_meta = 0usize;
    let meta_out = reader.stream_file(file, stat.size, 0, None, false, |raw| {
        if let Some(m) = parse_meta_line(raw) {
            meta = Some(m);
            return ControlFlow::Break(());
        }
        lines_before_meta += 1;
        ControlFlow::Continue(())
    })?;
    let Some((thread_id, is_sub, locator)) = meta else {
        let mut counts = ParseCounts::default();
        counts.skip.unknown_shape += 1;
        return Ok(CodexStreamResult {
            lines: Vec::new(),
            counts,
            outcome: StreamOutcome {
                consumed_offset: meta_out.consumed_offset,
                hit_deadline: false,
                oversized_lines: meta_out.oversized_lines,
            },
            prompt_counter: 0,
        });
    };
    if is_sub {
        return Ok(CodexStreamResult {
            lines: Vec::new(),
            counts: ParseCounts::default(),
            outcome: StreamOutcome {
                consumed_offset: stat.size,
                hit_deadline: false,
                oversized_lines: 0,
            },
            prompt_counter: 0,
        });
    }

    let resume_from = if start_offset > 0 {
        start_offset
    } else if lines_before_meta == 0 {
        // Common case: line 1 was `session_meta` (KnownOther), so skip re-reading line 1.
        meta_out.consumed_offset
    } else {
        0
    };
    let since = window_start(now);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
    let mut prompt_n = if start_offset > 0 {
        u64::from(start_counter)
    } else {
        0
    };
    let locator_opt = (!locator.is_empty()).then_some(locator.as_str());
    let outcome = reader.stream_file(file, stat.size, resume_from, deadline, false, |raw| {
        parse_codex_line(
            raw,
            &thread_id,
            locator_opt,
            since,
            now,
            &mut prompt_n,
            &mut lines,
            &mut counts,
        );
        ControlFlow::Continue(())
    })?;
    Ok(CodexStreamResult {
        lines,
        counts,
        outcome,
        prompt_counter: u32::try_from(prompt_n).unwrap_or(u32::MAX),
    })
}

/// Plain `*.jsonl` under `sessions/YYYY/MM/DD/`. `.jsonl.zst` is a documented
/// gap and is never opened. Refuses all symlinks via `lstat`.
pub(super) fn discover_files(
    root: &Path,
    mut dir_cache: Option<&mut DirListingCache>,
    sweep_start: SystemTime,
    use_dir_cache: bool,
) -> Vec<(PathBuf, FileStat)> {
    let since = sweep_start
        .checked_sub(Duration::from_secs(DAYS as u64 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Some(entries) = list_dir(&dir, dir_cache.as_deref_mut(), sweep_start, use_dir_cache)
        else {
            continue;
        };
        for entry in entries.iter() {
            let path = dir.join(&entry.name);
            if entry.is_dir {
                stack.push(path);
                continue;
            }
            if !entry.is_file {
                continue;
            }
            let name = entry.name.to_str().unwrap_or("");
            // Plain .jsonl only — never .jsonl.zst.
            if !name.ends_with(".jsonl") || name.ends_with(".jsonl.zst") {
                continue;
            }
            let Some(stat) = lstat_regular(&path) else {
                continue;
            };
            if stat.modified_since(since) {
                files.push((path, stat));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[cfg(test)]
fn codex_files(root: &Path) -> Vec<PathBuf> {
    discover_files(root, None, SystemTime::now(), false)
        .into_iter()
        .map(|(p, _)| p)
        .collect()
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    file: &File,
    result: &CodexStreamResult,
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
        counter: result.prompt_counter,
        flags,
        tail_tag,
    }
}

impl Cli {
    pub(crate) fn feed_codex(&self, wait: Duration) -> Result<u8, Fail> {
        self.feed_dir(
            Feeder::Codex,
            "feed-codex",
            "No Codex sessions found. Pass the folder, for example ~/.codex/sessions",
            wait,
            |arg| match arg {
                None => default_root(),
                Some(dir) => {
                    let path = PathBuf::from(dir);
                    // Accept CODEX_HOME or its sessions/ folder.
                    Some(if path.join("sessions").is_dir() {
                        path.join("sessions")
                    } else {
                        path
                    })
                }
            },
            |root, now, sweep_start, cache, key| {
                let mut reader = JsonlReader::new();
                let mut lines = Vec::new();
                let mut counts = ParseCounts::default();
                let mut updates = Vec::new();
                for (path, stat) in discover_files(root, None, sweep_start, false) {
                    let path_tag = key.map(|k| k.path_tag(SLOT_CODEX, &path));
                    let stat_tag = key.map(|k| k.stat_tag(&stat));
                    if let (Some(c), Some(pt), Some(st)) = (cache, path_tag, stat_tag)
                        && c.is_clean(&pt, &st, &stat, sweep_start)
                    {
                        continue;
                    }
                    let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                        continue;
                    };
                    let (start_offset, start_counter, prior_flags) = match (cache, key, path_tag) {
                        (Some(c), Some(k), Some(pt)) => c
                            .tail_resume(&pt, &open_stat, &file, k)
                            .unwrap_or((0, 0, 0)),
                        _ => (0, 0, 0),
                    };
                    let Ok(res) = parse_file(
                        &mut reader,
                        &mut file,
                        &open_stat,
                        start_offset,
                        start_counter,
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
    use crate::feed::test_support::{HOME_ENV, now, refs, texts};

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
    fn keeps_typed_codex_prompts_and_assistant_replies() {
        let thread = "11111111-1111-4111-8111-111111111111";
        let file = [
            codex_meta_line(thread, None, "/home/k/src/widgets"),
            codex_user(r#""Fix the flaky auth refresh test""#),
            // Mixed content: keep input_text, drop image.
            r#"{"timestamp":"2026-10-14T09:01:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Then open a PR"},{"type":"input_image","image_url":"file://x.png"}]}}"#.to_string(),
            // Injected AGENTS.md then real prompt in one message.
            r###"{"timestamp":"2026-10-14T09:02:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /home/k/src/widgets\n\n<INSTRUCTIONS>\nrules\n</INSTRUCTIONS>"},{"type":"input_text","text":"## My request for Codex:\nShip the fix"}]}}"###.to_string(),
            // Assistant plain-text reply -> kept with Codex prefix; developer / tool / reasoning -> skipped.
            r#"{"timestamp":"2026-10-14T09:03:00Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Fixed auth refresh and opened PR #9."}]}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:01Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"sys"}]}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:02Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{}"}}"#.into(),
            r#"{"timestamp":"2026-10-14T09:03:03Z","type":"response_item","payload":{"type":"reasoning","summary":[]}}"#.into(),
            // Assistant reply with secret -> rejected by secret gate.
            r#"{"timestamp":"2026-10-14T09:03:04Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Found key ghp_abc123456789"}]}}"#.into(),
            // Secret user prompt after strip.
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
                "Ship the fix",
                "Codex: Fixed auth refresh and opened PR #9.",
            ]
        );
        assert_eq!(secret, 2);
        assert_eq!(skip.total(), 0);
        assert_eq!(lines[0].feeder(), Feeder::Codex);
        assert_eq!(lines[0].reference(), Some(format!("{thread}:1").as_str()));
        assert!(
            lines[3]
                .reference()
                .unwrap()
                .starts_with(&format!("{thread}:a:"))
        );
        assert_eq!(lines[0].locator(), Some("widgets"));
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T09:00:00Z"
        );
        // Ref never holds prompt text.
        for line in &lines {
            let r = line.reference().unwrap();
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
        assert_eq!(lines[0].reference(), Some(format!("{thread}:1").as_str()));
        assert!(!lines[0].reference().unwrap().contains("preview"));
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

    #[test]
    fn streaming_parser_handles_giant_tool_outputs_and_exact_skip_counts() {
        let thread = "abababab-abab-4bab-8bab-abababababab";
        let blob = "y".repeat(300 * 1024);
        let file = [
            codex_meta_line(thread, None, "/home/k/src/widgets"),
            codex_user(r#""first real prompt""#),
            // Giant 300 KiB function_call_output — quiet skip.
            format!(
                r#"{{"timestamp":"2026-10-14T09:01:00Z","type":"response_item","payload":{{"type":"function_call_output","call_id":"c1","output":"{blob}"}}}}"#
            ),
            // Giant 300 KiB reasoning — quiet skip.
            format!(
                r#"{{"timestamp":"2026-10-14T09:01:10Z","type":"response_item","payload":{{"type":"reasoning","encrypted_content":"{blob}","summary":[{{"type":"summary_text","text":"{blob}"}}]}}}}"#
            ),
            // Giant 300 KiB assistant message (and reversed key order content-before-role) — quiet skip.
            format!(
                r#"{{"timestamp":"2026-10-14T09:01:20Z","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{blob}"}}]}}}}"#
            ),
            format!(
                r#"{{"timestamp":"2026-10-14T09:01:25Z","type":"response_item","payload":{{"content":[{{"type":"output_text","text":"{blob}"}}],"role":"assistant","type":"message"}}}}"#
            ),
            // Giant 300 KiB event_msg — quiet skip.
            format!(
                r#"{{"timestamp":"2026-10-14T09:01:30Z","type":"event_msg","payload":{{"type":"agent_reasoning","blob":"{blob}"}}}}"#
            ),
            // Exact SkipCounts cases:
            // 1x unknown_outer
            r#"{"timestamp":"2026-10-14T09:02:00Z","type":"future_outer","payload":{"x":1}}"#.to_owned(),
            // 1x unknown_payload
            r#"{"timestamp":"2026-10-14T09:02:01Z","type":"response_item","payload":{"type":"future_payload"}}"#.to_owned(),
            // 1x unknown_role (even when content precedes role with non-array shape!)
            r#"{"timestamp":"2026-10-14T09:02:02Z","type":"response_item","payload":{"content":"bad","role":"alien","type":"message"}}"#.to_owned(),
            // 3x unknown_shape: bad content, missing part text, invalid JSON
            r#"{"timestamp":"2026-10-14T09:02:03Z","type":"response_item","payload":{"type":"message","role":"user","content":123}}"#.to_owned(),
            r#"{"timestamp":"2026-10-14T09:02:04Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text"}]}}"#.to_owned(),
            "{broken-json".to_owned(),
            // 1x bad_timestamp (still advances prompt_n to 2!)
            r#"{"timestamp":"bad","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"bad ts prompt"}]}}"#.to_owned(),
            // 1x secret (advances prompt_n to 3!)
            codex_user(r#""token sk-ant-abc123""#),
            // Final prompt (prompt_n = 4)
            codex_user(r#""second real prompt""#),
        ]
        .join("\n");
        let (lines, secret, skip) = codex_lines(file.as_bytes(), thread, "widgets", now());
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].text(), "first real prompt");
        assert!(lines[1].text().starts_with("Codex: yyy"));
        assert_eq!(lines[1].text().len(), crate::feed::MAX_ASSISTANT_TEXT);
        assert!(lines[2].text().starts_with("Codex: yyy"));
        assert_eq!(lines[2].text().len(), crate::feed::MAX_ASSISTANT_TEXT);
        assert_eq!(lines[3].text(), "second real prompt");
        assert_eq!(lines[0].reference(), Some(format!("{thread}:1").as_str()));
        assert!(
            lines[1]
                .reference()
                .unwrap()
                .starts_with(&format!("{thread}:a:"))
        );
        assert!(
            lines[2]
                .reference()
                .unwrap()
                .starts_with(&format!("{thread}:a:"))
        );
        assert_eq!(lines[3].reference(), Some(format!("{thread}:4").as_str()));
        assert_eq!(secret, 1);
        assert_eq!(
            skip,
            SkipCounts {
                unknown_outer: 1,
                unknown_payload: 1,
                unknown_role: 1,
                unknown_shape: 3,
                bad_timestamp: 1,
                old_session: 0,
            }
        );
    }
}
