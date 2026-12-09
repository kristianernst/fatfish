//! `fatfish feed-codex`: Codex CLI rollout feeder.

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

use super::{DAYS, MAX_TEXT, NonNull, OptStr, SkipCounts, clean, cut, home, utc_second};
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
    KnownSkip,
    Unknown,
}

enum CodexPart<'de> {
    Invalid,
    Ignore,
    InputText(Cow<'de, str>),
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
                // None = unseen, Some(None) = non-string, Some(Some(true)) = input_text,
                // Some(Some(false)) = other string type (quiet drop).
                let mut kind: Option<Option<bool>> = None;
                let mut text: Option<Cow<'de, str>> = None;
                while let Some(key) = map.next_key::<PartField>()? {
                    match key {
                        PartField::Type => match map.next_value::<OptStr<'de>>()?.0 {
                            Some(s) if s == "input_text" => kind = Some(Some(true)),
                            Some(_) => {
                                kind = Some(Some(false));
                                text = None;
                            }
                            None => {
                                kind = Some(None);
                                text = None;
                            }
                        },
                        PartField::Text => {
                            if matches!(kind, Some(None) | Some(Some(false))) {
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
                    Some(Some(true)) => match text {
                        Some(text) => Ok(CodexPart::InputText(text)),
                        None => Ok(CodexPart::Invalid),
                    },
                    Some(Some(false)) => Ok(CodexPart::Ignore),
                    _ => Ok(CodexPart::Invalid),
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
    Texts(Vec<Cow<'de, str>>),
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
                let mut texts = Vec::new();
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
                                        texts.push(Cow::Borrowed(stripped));
                                    }
                                }
                                Cow::Owned(s) => {
                                    let stripped = strip_codex_prefix(&s);
                                    if !stripped.is_empty() {
                                        texts.push(Cow::Owned(stripped.to_owned()));
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(CodexContent::Texts(texts))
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
                                    Some("assistant" | "developer" | "system" | "tool") => {
                                        RoleKind::KnownSkip
                                    }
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
    Prompt(String),
    SkipQuiet,
    UnknownPayload,
    UnknownRole,
    UnknownShape,
}

/// Classify a `response_item` payload into a user prompt, quiet skip, or exact
/// `SkipCounts` bucket without allocating a DOM tree.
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
    match role {
        RoleKind::User => {}
        RoleKind::KnownSkip => return CodexPromptOutcome::SkipQuiet,
        RoleKind::Unknown => return CodexPromptOutcome::UnknownRole,
        RoleKind::MissingOrNonStr => return CodexPromptOutcome::UnknownShape,
    }
    let CodexContent::Texts(texts) = content else {
        return CodexPromptOutcome::UnknownShape;
    };
    let joined: Cow<'_, str> = match texts.as_slice() {
        [] => return CodexPromptOutcome::SkipQuiet,
        [one] => Cow::Borrowed(one.as_ref()),
        many => Cow::Owned(many.join("\n")),
    };
    let text = joined.trim();
    // Strip injected context before the empty check (and before secret skip).
    if text.is_empty() {
        return CodexPromptOutcome::SkipQuiet;
    }
    CodexPromptOutcome::Prompt(clean(cut(text, MAX_TEXT)))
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
) -> (Vec<Line>, usize, SkipCounts) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret, mut skip) = (Vec::new(), 0, SkipCounts::default());
    let mut prompt_n: u64 = 0;
    let locator = (!locator.is_empty()).then_some(locator);
    for raw in bytes.split(|b| *b == b'\n') {
        if raw.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<CodexLine<'_>>(raw) else {
            skip.unknown_shape += 1;
            continue;
        };
        match entry.outer {
            OuterKind::ResponseItem => {}
            OuterKind::KnownOther => continue,
            OuterKind::Unknown => {
                skip.unknown_outer += 1;
                continue;
            }
            OuterKind::Missing | OuterKind::InvalidType => {
                skip.unknown_shape += 1;
                continue;
            }
        }
        let Some(payload) = entry.payload else {
            skip.unknown_shape += 1;
            continue;
        };
        let text = match codex_prompt(payload) {
            CodexPromptOutcome::Prompt(text) => text,
            CodexPromptOutcome::SkipQuiet => continue,
            CodexPromptOutcome::UnknownPayload => {
                skip.unknown_payload += 1;
                continue;
            }
            CodexPromptOutcome::UnknownRole => {
                skip.unknown_role += 1;
                continue;
            }
            CodexPromptOutcome::UnknownShape => {
                skip.unknown_shape += 1;
                continue;
            }
        };
        // Advance before time/secret filters so refs stay fixed as prompts age out.
        prompt_n += 1;
        let Some(at) = entry
            .timestamp
            .as_deref()
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            skip.bad_timestamp += 1;
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        let raw_ref = format!("{thread_id}:{prompt_n}");
        let captured = utc_second(at);
        match Line::with_captured(
            Feeder::Codex,
            Zeroizing::new(text),
            Some(cut(&raw_ref, 200)),
            locator,
            Some(captured),
        ) {
            Ok(line) => lines.push(line),
            Err(reject) if reject.code == "secret_detected" => secret += 1,
            Err(_) => {}
        }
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

/// Read session_meta from a rollout: thread id, optional parent_thread_id, cwd.
fn codex_meta(bytes: &[u8]) -> Option<(String, bool, String)> {
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<CodexMetaLine<'_>>(raw) else {
            continue;
        };
        if !entry.is_session_meta {
            continue;
        }
        let payload = entry.payload?;
        let id = if payload.id_present {
            payload.id?
        } else {
            payload.session_id?
        };
        let locator = payload
            .cwd
            .as_deref()
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "codex".into());
        return Some((id.into_owned(), payload.is_sub, locator));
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
        self.feed_dir(
            Feeder::Codex,
            "feed-codex",
            "No Codex sessions found. Pass the folder, for example ~/.codex/sessions",
            wait,
            |arg| match arg {
                None => codex_sessions_dir(),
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
            |root, now| {
                let (mut lines, mut secret, mut skip) = (Vec::new(), 0, SkipCounts::default());
                for file in codex_files(root) {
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
                    skip.add(more_skip);
                }
                (lines, secret, skip)
            },
        )
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(lines[0].feeder(), Feeder::Codex);
        assert_eq!(lines[0].reference(), Some(format!("{thread}:1").as_str()));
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
        assert_eq!(texts(&lines), ["first real prompt", "second real prompt"]);
        assert_eq!(refs(&lines), [format!("{thread}:1"), format!("{thread}:4")]);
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
