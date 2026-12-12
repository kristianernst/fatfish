//! `fatfish feed-cursor`: Cursor CLI transcript feeder.

use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use time::{
    Date, Month, OffsetDateTime, Time, UtcOffset, Weekday, format_description::well_known::Rfc3339,
};
use zeroize::Zeroizing;

#[cfg(test)]
use super::SkipCounts;
use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE, SLOT_CURSOR};
use super::jsonl::{
    DirListingCache, FileStat, JsonlReader, list_dir, lstat_regular, open_regular_nofollow,
};
use super::{
    DAYS, MAX_TEXT, OptStr, ParseCounts, check_window, clean, cut, format_assistant_reply, home,
    push_line, utc_second, window_start,
};
use crate::{Cli, Fail};

/// Harness-injected `<user_query>` prefixes (CursorDump parser.rs INJECTED_QUERY_PREFIXES,
/// observed July 2026 — UNVERIFIED against an official Cursor schema).
const CURSOR_INJECTED_QUERY_PREFIXES: &[&str] = &[
    "The beginning of the above subagent result",
    "The above subagent result",
    "A subagent has completed",
    "The background shell command",
    "Briefly inform the user about the task result",
];

/// Inner text of the first `<timestamp>…</timestamp>` pair, if any.
fn cursor_timestamp_tag(text: &str) -> Option<&str> {
    const OPEN: &str = "<timestamp>";
    const CLOSE: &str = "</timestamp>";
    let start = text.find(OPEN)? + OPEN.len();
    let end = text[start..].find(CLOSE)? + start;
    let inner = text[start..end].trim();
    (!inner.is_empty()).then_some(inner)
}

/// Exact harness shape (UNVERIFIED): `Weekday, Mon D, YYYY, H:MM AM/PM (UTC±H[:MM])`.
/// Weekday must match the calendar date; a mismatch rejects the parse (fall back).
fn cursor_parse_harness_time(raw: &str) -> Option<OffsetDateTime> {
    let s = raw.trim();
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
    cursor_parse_harness_time(cursor_timestamp_tag(prefix)?)
}

/// Join every `<user_query>…</user_query>` body (CursorDump extract_user_query).
fn cursor_user_query(text: &str) -> Option<Cow<'_, str>> {
    let mut queries = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<user_query>") {
        let after = &rest[start + "<user_query>".len()..];
        if let Some(end) = after.find("</user_query>") {
            let q = after[..end].trim();
            if !q.is_empty() {
                queries.push(q);
            }
            rest = &after[end + "</user_query>".len()..];
        } else {
            let q = after.trim();
            if !q.is_empty() {
                queries.push(q);
            }
            break;
        }
    }
    match queries.as_slice() {
        [] => None,
        [one] => Some(Cow::Borrowed(*one)),
        many => Some(Cow::Owned(many.join("\n\n"))),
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
    is_assistant: bool,
}

enum CursorRole {
    MissingOrNonStr,
    User,
    Assistant,
    Unknown,
}

enum TimestampField<'de> {
    Absent,
    Str(Cow<'de, str>),
    InvalidType,
}

impl<'de> Deserialize<'de> for TimestampField<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TsVisitor;
        impl<'de> Visitor<'de> for TsVisitor {
            type Value = TimestampField<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("timestamp value")
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(TimestampField::Str(Cow::Borrowed(v)))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(TimestampField::Str(Cow::Owned(v.to_owned())))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(TimestampField::Str(Cow::Owned(v)))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TimestampField::InvalidType)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(TimestampField::InvalidType)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(TimestampField::InvalidType)
            }
        }
        deserializer.deserialize_any(TsVisitor)
    }
}

enum CursorPart<'de> {
    Invalid,
    Ignore,
    Text(Cow<'de, str>),
}

impl<'de> Deserialize<'de> for CursorPart<'de> {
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
                        f.write_str("cursor part field")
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
            type Value = CursorPart<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cursor content part")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                // None = unseen, Some(None) = non-string, Some(Some(true)) = "text",
                // Some(Some(false)) = other string type (tool_use / attachment, quiet drop).
                let mut kind: Option<Option<bool>> = None;
                let mut text: Option<Cow<'de, str>> = None;
                while let Some(key) = map.next_key::<PartField>()? {
                    match key {
                        PartField::Type => match map.next_value::<OptStr<'de>>()?.0 {
                            Some(s) if s == "text" => kind = Some(Some(true)),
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
                        Some(text) => Ok(CursorPart::Text(text)),
                        None => Ok(CursorPart::Invalid),
                    },
                    Some(Some(false)) => Ok(CursorPart::Ignore),
                    _ => Ok(CursorPart::Invalid),
                }
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorPart::Invalid)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CursorPart::Invalid)
            }
        }
        deserializer.deserialize_any(PartVisitor)
    }
}

enum CursorContent<'de> {
    InvalidShape,
    Str(Cow<'de, str>),
    Texts(Vec<Cow<'de, str>>),
}

impl<'de> Deserialize<'de> for CursorContent<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor;
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = CursorContent<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cursor message content")
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(CursorContent::Str(Cow::Borrowed(v)))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(CursorContent::Str(Cow::Owned(v.to_owned())))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(CursorContent::Str(Cow::Owned(v)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut texts = Vec::new();
                while let Some(part) = seq.next_element::<CursorPart<'de>>()? {
                    match part {
                        CursorPart::Ignore => {}
                        CursorPart::Text(text) => texts.push(text),
                        CursorPart::Invalid => {
                            while seq.next_element::<IgnoredAny>()?.is_some() {}
                            return Ok(CursorContent::InvalidShape);
                        }
                    }
                }
                Ok(CursorContent::Texts(texts))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorContent::InvalidShape)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(CursorContent::InvalidShape)
            }
        }
        deserializer.deserialize_any(ContentVisitor)
    }
}

struct CursorMessage<'de>(CursorContent<'de>);

impl<'de> Deserialize<'de> for CursorMessage<'de> {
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
                        f.write_str("cursor message field")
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
            type Value = CursorMessage<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cursor message object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut content = CursorContent::InvalidShape;
                while let Some(key) = map.next_key::<MsgField>()? {
                    match key {
                        MsgField::Content => content = map.next_value::<CursorContent<'de>>()?,
                        MsgField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(CursorMessage(content))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CursorMessage(CursorContent::InvalidShape))
            }
        }
        deserializer.deserialize_any(MsgVisitor)
    }
}

struct CursorLine<'de> {
    is_turn_ended: bool,
    role: CursorRole,
    timestamp: TimestampField<'de>,
    content: CursorContent<'de>,
}

impl<'de> Deserialize<'de> for CursorLine<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum LineField {
            Type,
            Role,
            Timestamp,
            Message,
            Other,
        }
        impl<'de> Deserialize<'de> for LineField {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = LineField;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("cursor line field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "type" => LineField::Type,
                            "role" => LineField::Role,
                            "timestamp" => LineField::Timestamp,
                            "message" => LineField::Message,
                            _ => LineField::Other,
                        })
                    }
                }
                d.deserialize_identifier(V)
            }
        }

        struct LineVisitor;
        impl<'de> Visitor<'de> for LineVisitor {
            type Value = CursorLine<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cursor record object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut is_turn_ended = false;
                let mut role = CursorRole::MissingOrNonStr;
                let mut timestamp = TimestampField::Absent;
                let mut content = CursorContent::InvalidShape;
                while let Some(key) = map.next_key::<LineField>()? {
                    let skip_body = is_turn_ended || matches!(role, CursorRole::Unknown);
                    match key {
                        LineField::Type => {
                            if map.next_value::<OptStr<'de>>()?.0.as_deref() == Some("turn_ended") {
                                is_turn_ended = true;
                                content = CursorContent::InvalidShape;
                            }
                        }
                        LineField::Role => {
                            if is_turn_ended {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                role = match map.next_value::<OptStr<'de>>()?.0.as_deref() {
                                    Some("user") => CursorRole::User,
                                    Some("assistant") => CursorRole::Assistant,
                                    Some(_) => {
                                        content = CursorContent::InvalidShape;
                                        CursorRole::Unknown
                                    }
                                    None => CursorRole::MissingOrNonStr,
                                };
                            }
                        }
                        LineField::Timestamp => {
                            if skip_body {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                timestamp = map.next_value::<TimestampField<'de>>()?;
                            }
                        }
                        LineField::Message => {
                            if skip_body {
                                map.next_value::<IgnoredAny>()?;
                            } else {
                                content = map.next_value::<CursorMessage<'de>>()?.0;
                            }
                        }
                        LineField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(CursorLine {
                    is_turn_ended,
                    role,
                    timestamp,
                    content,
                })
            }
        }
        deserializer.deserialize_map(LineVisitor)
    }
}

enum CursorPromptOutcome {
    Prompt(CursorPrompt),
    SkipQuiet,
    UnknownRole,
    UnknownShape,
}

/// Typed user prompt or Cursor assistant plain-text reply from one Cursor JSONL record.
/// Strip injected context before secret/empty. The `<timestamp>` prefix is never
/// part of the stored text (only `<user_query>` is kept for user turns, and plain
/// `text` blocks for assistant turns).
fn cursor_prompt(entry: &CursorLine<'_>) -> CursorPromptOutcome {
    // Control records: {"type":"turn_ended",…} — quiet skip (CursorDump).
    if entry.is_turn_ended {
        return CursorPromptOutcome::SkipQuiet;
    }
    let is_assistant = match entry.role {
        CursorRole::User => false,
        CursorRole::Assistant => true,
        CursorRole::Unknown => return CursorPromptOutcome::UnknownRole,
        CursorRole::MissingOrNonStr => return CursorPromptOutcome::UnknownShape,
    };
    let joined: Cow<'_, str> = match &entry.content {
        CursorContent::InvalidShape => return CursorPromptOutcome::UnknownShape,
        CursorContent::Str(s) => Cow::Borrowed(s.as_ref()),
        CursorContent::Texts(texts) => match texts.as_slice() {
            [] => Cow::Borrowed(""),
            [one] => Cow::Borrowed(one.as_ref()),
            many => Cow::Owned(many.join("\n")),
        },
    };
    if is_assistant {
        let Some(reply) = format_assistant_reply("Cursor", &joined) else {
            return CursorPromptOutcome::SkipQuiet;
        };
        return CursorPromptOutcome::Prompt(CursorPrompt {
            text: reply,
            own_at: None,
            is_assistant: true,
        });
    }
    // Tag parse before stripping to user_query; malformed tags fall back (not an error).
    let tagged = cursor_tagged_time(&joined);
    // Strip to <user_query> before secret/empty (no tag => harness context only).
    let Some(query) = cursor_user_query(&joined) else {
        return CursorPromptOutcome::SkipQuiet;
    };
    if cursor_injected_query(&query) {
        return CursorPromptOutcome::SkipQuiet;
    }
    let text = query.trim();
    if text.is_empty() {
        return CursorPromptOutcome::SkipQuiet;
    }
    CursorPromptOutcome::Prompt(CursorPrompt {
        text: clean(cut(text, MAX_TEXT)),
        own_at: tagged,
        is_assistant: false,
    })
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
fn parse_cursor_raw_line(
    raw: &[u8],
    prompts: &mut Vec<(CursorPrompt, bool)>,
    counts: &mut ParseCounts,
) {
    if raw.iter().all(|b| b.is_ascii_whitespace()) {
        return;
    }
    let Ok(entry) = serde_json::from_slice::<CursorLine<'_>>(raw) else {
        counts.skip.unknown_shape += 1;
        return;
    };
    match cursor_prompt(&entry) {
        CursorPromptOutcome::Prompt(mut prompt) => {
            let mut bad_time = false;
            match &entry.timestamp {
                TimestampField::Absent => {}
                TimestampField::Str(s) => match OffsetDateTime::parse(s, &Rfc3339) {
                    Ok(at) => {
                        if prompt.own_at.is_none() {
                            prompt.own_at = Some(at);
                        }
                    }
                    Err(_) => bad_time = true,
                },
                TimestampField::InvalidType => bad_time = true,
            }
            prompts.push((prompt, bad_time));
        }
        CursorPromptOutcome::SkipQuiet => {}
        CursorPromptOutcome::UnknownRole => counts.skip.unknown_role += 1,
        CursorPromptOutcome::UnknownShape => counts.skip.unknown_shape += 1,
    }
}

fn finalize_cursor_prompts(
    prompts: Vec<(CursorPrompt, bool)>,
    session_id: &str,
    locator: &str,
    file_mtime: OffsetDateTime,
    file_birth: Option<OffsetDateTime>,
    now: OffsetDateTime,
    counts: &mut ParseCounts,
) -> Vec<Line> {
    // Ignore injected/subagent-only transcripts that contain zero real human prompts.
    if !prompts.iter().any(|(p, _)| !p.is_assistant) {
        return Vec::new();
    }
    let since = window_start(now);
    let first_parsed = prompts
        .iter()
        .find_map(|(p, bad)| if *bad { None } else { p.own_at });
    let birth_old = file_birth.is_some_and(|birth| birth <= since);
    if first_parsed.is_none() && birth_old {
        counts.skip.old_session += prompts.len();
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut prompt_n: u64 = 0;
    let mut reply_n: u64 = 0;
    let mut last_parsed: Option<OffsetDateTime> = None;
    let locator = (!locator.is_empty()).then_some(locator);
    for (prompt, bad_time) in prompts {
        let raw_ref = if prompt.is_assistant {
            reply_n += 1;
            format!("{session_id}:a:{reply_n}")
        } else {
            prompt_n += 1;
            format!("{session_id}:{prompt_n}")
        };
        if bad_time {
            counts.skip.bad_timestamp += 1;
            continue;
        }
        let at = if let Some(own) = prompt.own_at {
            last_parsed = Some(own);
            own
        } else if let Some(first) = first_parsed {
            // Leading untagged with an old birth: do not borrow a later tag.
            if last_parsed.is_none() && birth_old {
                counts.skip.old_session += 1;
                continue;
            }
            // Before the first parsed tag: first parsed. After: last parsed before.
            last_parsed.unwrap_or(first)
        } else {
            file_mtime
        };
        if !check_window(at, since, now, counts) {
            continue;
        }
        let captured = utc_second(at);
        push_line(
            &mut lines,
            counts,
            Line::with_captured(
                Feeder::Cursor,
                Zeroizing::new(prompt.text),
                Some(cut(&raw_ref, 200)),
                locator,
                Some(captured),
            ),
        );
    }
    lines
}

pub(super) struct CursorStreamResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
}

/// Streams a Cursor JSONL transcript from offset 0 over `reader`'s reused 256 KiB buffer.
pub(super) fn parse_file(
    reader: &mut JsonlReader,
    file: &mut File,
    stat: &FileStat,
    session_id: &str,
    locator: &str,
    now: OffsetDateTime,
) -> std::io::Result<CursorStreamResult> {
    let mut prompts = Vec::new();
    let mut counts = ParseCounts::default();
    reader.stream_file(file, stat.size, 0, None, true, |raw| {
        parse_cursor_raw_line(raw, &mut prompts, &mut counts);
        ControlFlow::Continue(())
    })?;
    let file_mtime = stat.mtime_odt().unwrap_or(now);
    let file_birth = stat.birth_odt();
    let lines = finalize_cursor_prompts(
        prompts,
        session_id,
        locator,
        file_mtime,
        file_birth,
        now,
        &mut counts,
    );
    Ok(CursorStreamResult { lines, counts })
}

#[cfg(test)]
fn cursor_lines(
    bytes: &[u8],
    session_id: &str,
    locator: &str,
    file_mtime: OffsetDateTime,
    file_birth: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> (Vec<Line>, usize, SkipCounts) {
    let mut reader = JsonlReader::new();
    let mut prompts = Vec::new();
    let mut counts = ParseCounts::default();
    let _ = reader.stream_reader(
        std::io::Cursor::new(bytes),
        0,
        Some(bytes.len() as u64),
        None,
        true,
        |raw| {
            parse_cursor_raw_line(raw, &mut prompts, &mut counts);
            ControlFlow::Continue(())
        },
    );
    let lines = finalize_cursor_prompts(
        prompts,
        session_id,
        locator,
        file_mtime,
        file_birth,
        now,
        &mut counts,
    );
    (lines, counts.secrets, counts.skip)
}

/// `$CURSOR_CONFIG_DIR`, else `~/.cursor`. Third-party readers (deja-vu) use
/// CURSOR_CONFIG_DIR; official Cursor docs for this env are UNVERIFIED.
fn cursor_home() -> Option<PathBuf> {
    match std::env::var_os("CURSOR_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home()?.join(".cursor")),
    }
}

pub(super) fn default_root() -> Option<PathBuf> {
    Some(cursor_home()?.join("projects"))
}

#[cfg(test)]
fn cursor_projects_dir() -> Option<PathBuf> {
    default_root()
}

/// `*.jsonl` under each project's `agent-transcripts/`: nested
/// `<session>/<session>.jsonl` (current) or flat `*.jsonl` (older). Never
/// opens `subagents/`. Symlinks are skipped via `lstat` (no follow).
pub(super) fn discover_files(
    root: &Path,
    mut dir_cache: Option<&mut DirListingCache>,
    sweep_start: SystemTime,
    use_dir_cache: bool,
) -> Vec<(PathBuf, FileStat, String, String)> {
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
        let locator = clean(&project.name.to_string_lossy());
        let transcripts = root.join(&project.name).join("agent-transcripts");
        let Some(entries) = list_dir(
            &transcripts,
            dir_cache.as_deref_mut(),
            sweep_start,
            use_dir_cache,
        ) else {
            continue;
        };
        for entry in entries.iter() {
            let path = transcripts.join(&entry.name);
            if entry.is_dir {
                let name = entry.name.to_string_lossy().into_owned();
                if name == "subagents" {
                    continue;
                }
                let nested = path.join(format!("{name}.jsonl"));
                let Some(stat) = lstat_regular(&nested) else {
                    continue;
                };
                if stat.modified_since(since) {
                    files.push((nested, stat, name, locator.clone()));
                }
            } else if entry.is_file {
                let name = entry.name.to_str().unwrap_or("");
                if !name.ends_with(".jsonl") {
                    continue;
                }
                let session = name.trim_end_matches(".jsonl").to_owned();
                let Some(stat) = lstat_regular(&path) else {
                    continue;
                };
                if stat.modified_since(since) {
                    files.push((path, stat, session, locator.clone()));
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[cfg(test)]
fn cursor_files(root: &Path) -> Vec<(PathBuf, String, String)> {
    discover_files(root, None, SystemTime::now(), false)
        .into_iter()
        .map(|(p, _, session, loc)| (p, session, loc))
        .collect()
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    result: &CursorStreamResult,
) -> CacheEntry {
    let flags = if result.counts.saw_future {
        FLAG_FUTURE
    } else {
        0
    };
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(stat),
        offset: 0,
        counter: 0,
        flags,
        tail_tag: [0u8; 8],
    }
}

impl Cli {
    pub(crate) fn feed_cursor(&self, wait: Duration) -> Result<u8, Fail> {
        self.feed_dir(
            Feeder::Cursor,
            "feed-cursor",
            "No Cursor CLI transcripts found. Pass the folder, for example ~/.cursor/projects",
            wait,
            |arg| match arg {
                None => default_root(),
                Some(dir) => {
                    let path = PathBuf::from(dir);
                    // Accept CURSOR_CONFIG_DIR / ~/.cursor or its projects/ folder.
                    Some(if path.join("projects").is_dir() {
                        path.join("projects")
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
                for (path, stat, session_id, locator) in
                    discover_files(root, None, sweep_start, false)
                {
                    let path_tag = key.map(|k| k.path_tag(SLOT_CURSOR, &path));
                    let stat_tag = key.map(|k| k.stat_tag(&stat));
                    if let (Some(c), Some(pt), Some(st)) = (cache, path_tag, stat_tag)
                        && c.is_clean(&pt, &st, &stat, sweep_start)
                    {
                        continue;
                    }
                    let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                        continue;
                    };
                    let Ok(res) = parse_file(
                        &mut reader,
                        &mut file,
                        &open_stat,
                        &session_id,
                        &locator,
                        now,
                    ) else {
                        continue;
                    };
                    if let (Some(k), Some(pt)) = (key, path_tag) {
                        updates.push(build_cache_entry(k, pt, &open_stat, &res));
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
    use crate::feed::test_support::{HOME_ENV, captured_rfc3339, now, refs, texts};

    fn cursor_user_line(query: &str) -> String {
        let text = format!("<user_query>{query}</user_query>");
        let escaped = serde_json::to_string(&text).unwrap();
        format!(r#"{{"role":"user","message":{{"content":[{{"type":"text","text":{escaped}}}]}}}}"#)
    }

    #[test]
    fn keeps_typed_cursor_prompts_and_assistant_text_replies() {
        let session = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let file = [
            // Typed prompt with harness wrapper.
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>Fix the flaky auth refresh test</user_query>"}]}}"#.to_string(),
            // Assistant plain text + tool_use -> keeps text only, drops tool_use.
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"Fixed auth refresh and verified tests pass."},{"type":"tool_use","name":"Read","input":{"path":"/x"}}]}}"#.to_string(),
            // Assistant with only tool_use -> quiet skip.
            r#"{"role":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"path":"/y"}}]}}"#.to_string(),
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
            [
                "Fix the flaky auth refresh test",
                "Cursor: Fixed auth refresh and verified tests pass.",
                "Then open a PR",
            ]
        );
        assert_eq!(secret, 1);
        assert_eq!(skip.total(), 0, "{skip:?}");
        assert_eq!(lines[0].feeder(), Feeder::Cursor);
        assert_eq!(lines[0].reference(), Some(format!("{session}:1").as_str()));
        assert_eq!(
            lines[1].reference(),
            Some(format!("{session}:a:1").as_str())
        );
        assert_eq!(lines[2].reference(), Some(format!("{session}:3").as_str()));
        assert_eq!(lines[0].locator(), Some("widgets"));
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T09:00:00Z"
        );
        assert!(!lines[0].text().contains("<timestamp>"));
        assert!(!lines[0].text().contains("Wednesday"));
        for line in &lines {
            let r = line.reference().unwrap();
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
        assert_eq!(ist.offset(), UtcOffset::from_hms(5, 30, 0).unwrap());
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
        let file = [
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>not a real stamp</timestamp>\n<user_query>first</user_query>"}]}}"#.to_string(),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 10:00 AM (UTC+0)</timestamp>\n<user_query>second</user_query>"}]}}"#.to_string(),
        ]
        .join("\n");
        let (lines, secret, skip) = cursor_lines(file.as_bytes(), session, "p", now(), None, now());
        assert_eq!(texts(&lines), ["first", "second"]);
        assert_eq!((secret, skip.total()), (0, 0));
        assert_eq!(
            captured_rfc3339(&lines),
            ["2026-10-14T10:00:00Z", "2026-10-14T10:00:00Z"]
        );
        for line in &lines {
            let text = line.text();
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
        assert_eq!(
            captured_rfc3339(&lines),
            [
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T11:00:00Z",
                "2026-10-14T11:00:00Z",
            ]
        );
        assert_eq!(
            refs(&lines),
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
        let quoted = "<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>";
        let query = format!("please compare {quoted} with wall clock");
        let file = cursor_user_line(&query);
        let mtime = now();
        let (lines, secret, skip) = cursor_lines(file.as_bytes(), session, "p", mtime, None, now());
        assert_eq!(secret, 0);
        assert_eq!(skip.total(), 0);
        assert_eq!(texts(&lines), std::slice::from_ref(&query));
        let captured = rfc3339(lines[0].captured().unwrap());
        assert_eq!(
            captured, "2026-10-14T12:00:00Z",
            "must use mtime, not quoted tag"
        );
        assert!(
            texts(&lines)[0].contains(quoted),
            "quoted tag must stay verbatim in stored text: {}",
            texts(&lines)[0]
        );
        let with_prefix = format!(
            r#"{{"role":"user","message":{{"content":[{{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 10:00 AM (UTC+0)</timestamp>\n<user_query>{query}</user_query>"}}]}}}}"#
        );
        let (lines, _, skip) =
            cursor_lines(with_prefix.as_bytes(), session, "p", mtime, None, now());
        assert_eq!(skip.total(), 0);
        assert_eq!(texts(&lines), [query]);
        let captured = rfc3339(lines[0].captured().unwrap());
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
        assert_eq!(
            captured_rfc3339(&lines),
            ["2026-10-14T09:00:00Z", "2026-10-14T09:00:00Z"]
        );
        // Refs still count the skipped leading prompt.
        assert_eq!(
            refs(&lines),
            [format!("{session}:2"), format!("{session}:3")]
        );

        // Young birth: leading run kept with first-parsed carry.
        let young = OffsetDateTime::parse("2026-10-10T00:00:00Z", &Rfc3339).unwrap();
        let (lines, _, skip) =
            cursor_lines(file.as_bytes(), session, "p", now(), Some(young), now());
        assert_eq!(skip.old_session, 0, "{skip:?}");
        assert_eq!(texts(&lines), ["early", "tagged", "after"]);
        assert_eq!(
            captured_rfc3339(&lines),
            [
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
            ]
        );
    }

    #[test]
    fn streaming_parser_handles_giant_assistant_tool_use_and_exact_skip_counts() {
        let session = "cdcdcdcd-cdcd-4dcd-8dcd-cdcdcdcdcdcd";
        let blob = "z".repeat(300 * 1024);
        let file = [
            // Prompt 1 with harness timestamp.
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Wednesday, Oct 14, 2026, 9:00 AM (UTC+0)</timestamp>\n<user_query>first cursor prompt</user_query>"}]}}"#.to_owned(),
            // Giant 300 KiB assistant line (role before message).
            format!(
                r#"{{"role":"assistant","message":{{"content":[{{"type":"text","text":"{blob}"}},{{"type":"tool_use","name":"Read","input":{{"blob":"{blob}"}}}}]}}}}"#
            ),
            // Giant 300 KiB assistant line (message before role).
            format!(
                r#"{{"message":{{"content":[{{"type":"text","text":"{blob}"}},{{"type":"tool_use","name":"Shell","input":{{"blob":"{blob}"}}}}]}},"role":"assistant"}}"#
            ),
            // Giant turn_ended control record — quiet skip.
            format!(r#"{{"type":"turn_ended","status":"success","trace":"{blob}"}}"#),
            // User prompt with giant tool_use attachment alongside real text (prompt 2).
            format!(
                r#"{{"role":"user","message":{{"content":[{{"type":"tool_use","name":"Attach","input":{{"blob":"{blob}"}}}},{{"type":"text","text":"<user_query>with tool attachment</user_query>"}}]}}}}"#
            ),
            // 1x unknown_role
            r#"{"role":"system","message":{"content":[{"type":"text","text":"x"}]}}"#.to_owned(),
            // 3x unknown_shape: non-object, bad content, bad part
            "[1,2,3]".to_owned(),
            r#"{"role":"user","message":{"content":false}}"#.to_owned(),
            r#"{"role":"user","message":{"content":[{"type":"text"}]}}"#.to_owned(),
            // 2x bad_timestamp: null timestamp (prompt 3) and invalid string timestamp (prompt 4)
            r#"{"timestamp":null,"role":"user","message":{"content":[{"type":"text","text":"<user_query>null ts</user_query>"}]}}"#.to_owned(),
            r#"{"timestamp":"nope","role":"user","message":{"content":[{"type":"text","text":"<user_query>bad ts</user_query>"}]}}"#.to_owned(),
            // 1x secret (prompt 5)
            cursor_user_line("use sk-ant-abc123"),
            // Final prompt (prompt 6)
            cursor_user_line("final cursor prompt"),
        ]
        .join("\n");
        let (lines, secret, skip) =
            cursor_lines(file.as_bytes(), session, "widgets", now(), None, now());
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].text(), "first cursor prompt");
        assert!(lines[1].text().starts_with("Cursor: zzz"));
        assert_eq!(lines[1].text().len(), crate::feed::MAX_ASSISTANT_TEXT);
        assert!(lines[2].text().starts_with("Cursor: zzz"));
        assert_eq!(lines[2].text().len(), crate::feed::MAX_ASSISTANT_TEXT);
        assert_eq!(lines[3].text(), "with tool attachment");
        assert_eq!(lines[4].text(), "final cursor prompt");
        assert_eq!(
            refs(&lines),
            [
                format!("{session}:1"),
                format!("{session}:a:1"),
                format!("{session}:a:2"),
                format!("{session}:2"),
                format!("{session}:6"),
            ]
        );
        assert_eq!(
            captured_rfc3339(&lines),
            [
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
                "2026-10-14T09:00:00Z",
            ]
        );
        assert_eq!(secret, 1);
        assert_eq!(
            skip,
            SkipCounts {
                unknown_outer: 0,
                unknown_payload: 0,
                unknown_role: 1,
                unknown_shape: 3,
                bad_timestamp: 2,
                old_session: 0,
            }
        );
    }
}
