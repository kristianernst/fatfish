//! One ingest line (schema v1): `v`, `feeder`, `text`, and an
//! optional `ref` and `locator`, at the top level or inside `item`, not both.
//! A git, shell, transcript, codex or cursor line may also carry `captured` at
//! the top level: a backfilled item keeps the time it happened. A line
//! with `gap: true` and only `v` and `feeder` records a coverage gap.

use serde_json::{Map, Value};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::ids::Feeder;

const MAX_TEXT_BYTES: usize = 32 * 1024;

/// An agent item's own ref (commit SHA, note id) and repo basename, for display
/// only. It rides in the encrypted envelope, so forget and expire take it too.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Item {
    reference: Option<String>,
    locator: Option<String>,
}

/// Why a ref, locator or `captured` time is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Issue {
    TooLong,
    Empty,
    Control,
    Dots,
    Path,
    /// Not an RFC 3339 time in UTC (`Z`).
    Time,
    Future,
    /// Already past the text retention.
    Expired,
}

impl Issue {
    /// A ref (200 bytes) or, with `locator`, a locator (512 bytes, a basename).
    pub fn of(value: &str, locator: bool) -> Option<Self> {
        let path = value.contains(['/', '\\']);
        match value {
            _ if value.len() > if locator { 512 } else { 200 } => Some(Self::TooLong),
            "" => Some(Self::Empty),
            _ if value.contains(char::is_control) => Some(Self::Control),
            "." | ".." if locator => Some(Self::Dots),
            _ if locator && path => Some(Self::Path),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::TooLong => "field_too_long",
            _ => "field_invalid",
        }
    }
}

impl Item {
    /// Over a cap is refused, never truncated. Neither may be empty or hold a
    /// control character (C0, DEL, C1); a locator is a basename only.
    pub fn new(reference: Option<&str>, locator: Option<&str>) -> Result<Self, &'static str> {
        let issues = [
            reference.and_then(|r| Issue::of(r, false)),
            locator.and_then(|l| Issue::of(l, true)),
        ];
        if issues.contains(&Some(Issue::TooLong)) {
            return Err("field_too_long");
        }
        if let Some(issue) = issues.into_iter().flatten().next() {
            return Err(issue.code());
        }
        Ok(Self {
            reference: reference.map(str::to_owned),
            locator: locator.map(str::to_owned),
        })
    }

    pub fn reference(&self) -> Option<&str> {
        self.reference.as_deref()
    }

    pub(crate) fn json(&self) -> Option<Value> {
        let mut item = Map::new();
        if let Some(reference) = &self.reference {
            item.insert("ref".into(), reference.as_str().into());
        }
        if let Some(locator) = &self.locator {
            item.insert("locator".into(), locator.as_str().into());
        }
        (!item.is_empty()).then_some(item.into())
    }
}

/// Why a line was refused: its v1 code and, for `field_invalid` and
/// `field_too_long`, the field (`ref`, `item.locator`, `item`, ...) and why.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reject {
    pub code: &'static str,
    pub field: Option<(&'static str, Issue)>,
}

impl From<&'static str> for Reject {
    fn from(code: &'static str) -> Self {
        Self { code, field: None }
    }
}

/// An item to store, or a coverage gap for one feeder.
pub enum Ingested {
    Item(Line),
    Gap(Feeder),
}

pub struct Line {
    pub(super) feeder: Feeder,
    pub(super) text: Zeroizing<String>,
    pub(super) item: Item,
    /// When a backfilled commit happened; the engine checks it against its clock.
    pub(super) captured: Option<OffsetDateTime>,
}

impl Line {
    /// One stdin line; the error is its rejection code.
    pub fn parse(raw: &[u8]) -> Result<Ingested, Reject> {
        let Ok(Value::Object(mut line)) = serde_json::from_slice(raw) else {
            return Err("invalid_json".into());
        };
        if line.contains_key("gap") {
            return gap_line(line);
        }
        let item = match line.remove("item") {
            None => None,
            Some(Value::Object(item)) => Some(item),
            Some(_) => return Err("invalid_json".into()),
        };
        let known = |map: &Map<String, Value>, keys: &[&str]| {
            map.keys().all(|k| keys.contains(&k.as_str()))
        };
        let top = if item.is_some() {
            &["v", "feeder", "text", "captured"][..]
        } else {
            &["v", "feeder", "text", "captured", "ref", "locator"]
        };
        if !known(&line, top)
            || item
                .as_ref()
                .is_some_and(|item| !known(item, &["ref", "locator"]))
        {
            return Err("unknown_field".into());
        }
        if line.get("v") != Some(&Value::from(1)) {
            return Err("unsupported_version".into());
        }
        let Some(feeder) = line
            .get("feeder")
            .and_then(Value::as_str)
            .and_then(Feeder::parse)
        else {
            return Err("unknown_feeder".into());
        };
        // RFC 3339 in UTC, as the contract writes times; notes and windows are stored now.
        let captured = match line.get("captured") {
            None => None,
            Some(_) if matches!(feeder, Feeder::Note | Feeder::Window) => {
                return Err("unknown_field".into());
            }
            Some(Value::String(at)) => match OffsetDateTime::parse(at, &Rfc3339) {
                Ok(at_utc) if at.ends_with('Z') && at.as_bytes()[10] == b'T' => Some(at_utc),
                _ => {
                    return Err(Reject {
                        code: "field_invalid",
                        field: Some(("captured", Issue::Time)),
                    });
                }
            },
            Some(_) => return Err("invalid_json".into()),
        };
        let text = match line.remove("text") {
            Some(Value::String(text)) => Zeroizing::new(text),
            None => return Err("empty_text".into()),
            Some(_) => return Err("invalid_json".into()),
        };
        // An item holds at least one of ref and locator.
        if item.as_ref().is_some_and(Map::is_empty) {
            return Err(Reject {
                code: "field_invalid",
                field: Some(("item", Issue::Empty)),
            });
        }
        let fields = item.as_ref().unwrap_or(&line);
        let field = |name| match fields.get(name) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.as_str())),
            Some(_) => Err(Reject::from("invalid_json")),
        };
        let line =
            Self::new(feeder, text, field("ref")?, field("locator")?).map_err(|mut reject| {
                if item.is_some() {
                    reject.field = reject.field.map(|(name, issue)| match name {
                        "ref" => ("item.ref", issue),
                        _ => ("item.locator", issue),
                    });
                }
                reject
            })?;
        Ok(Ingested::Item(Self { captured, ..line }))
    }

    /// A line from flags (`--feeder note --text`), checked like a stdin line.
    pub fn new(
        feeder: Feeder,
        text: Zeroizing<String>,
        reference: Option<&str>,
        locator: Option<&str>,
    ) -> Result<Self, Reject> {
        if text.is_empty() {
            return Err("empty_text".into());
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err("text_too_large".into());
        }
        let item = Item::new(reference, locator).map_err(|code| {
            // The field Item::new refused, by the same rules.
            let fields = [("ref", reference, false), ("locator", locator, true)];
            let field = fields.into_iter().find_map(|(name, value, locator)| {
                let issue = Issue::of(value?, locator)?;
                (issue.code() == code).then_some((name, issue))
            });
            Reject { code, field }
        })?;
        if [Some(text.as_str()), reference, locator]
            .into_iter()
            .flatten()
            .any(looks_secret)
        {
            return Err("secret_detected".into());
        }
        Ok(Self {
            feeder,
            text,
            item,
            captured: None,
        })
    }
}

fn gap_line(mut line: Map<String, Value>) -> Result<Ingested, Reject> {
    if line.remove("gap") != Some(Value::Bool(true)) {
        return Err("invalid_json".into());
    }
    if line.keys().any(|key| key != "v" && key != "feeder") {
        return Err("unknown_field".into());
    }
    if line.get("v") != Some(&Value::from(1)) {
        return Err("unsupported_version".into());
    }
    // Shell, transcript and codex feeders record no gaps.
    match line
        .get("feeder")
        .and_then(Value::as_str)
        .and_then(Feeder::parse)
    {
        Some(feeder @ (Feeder::Git | Feeder::Note | Feeder::Window)) => Ok(Ingested::Gap(feeder)),
        _ => Err("unknown_feeder".into()),
    }
}

/// The plan's secret gate: such a line is rejected, never redacted.
pub fn looks_secret(text: &str) -> bool {
    let bytes = text.as_bytes();
    let after = |prefix: &'static str| {
        text.match_indices(prefix)
            .map(move |(i, _)| i + prefix.len())
    };
    let run = |from: usize, ok: fn(&u8) -> bool| bytes[from..].iter().take_while(|b| ok(b)).count();
    let key = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-';
    let b64url = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-';
    let upper = |b: &u8| b.is_ascii_uppercase() || *b == b' ';
    let is_jwt = after("eyJ").any(|i| {
        let h = run(i, b64url);
        if h < 7 || bytes.get(i + h) != Some(&b'.') {
            return false;
        }
        let p_start = i + h + 1;
        let p = run(p_start, b64url);
        if p < 8 || bytes.get(p_start + p) != Some(&b'.') {
            return false;
        }
        let s_start = p_start + p + 1;
        run(s_start, b64url) >= 8
    });
    [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "sk-ant-",
        "xoxa-",
        "xoxb-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
    ]
    .iter()
    .any(|p| text.contains(p))
        || after("sk-").any(|i| run(i, u8::is_ascii_alphanumeric) >= 20)
        || after("AKIA").any(|i| run(i, |b| b.is_ascii_digit() || b.is_ascii_uppercase()) >= 16)
        || after("ASIA").any(|i| run(i, |b| b.is_ascii_digit() || b.is_ascii_uppercase()) >= 16)
        || after("AIza").any(|i| run(i, key) >= 35)
        || after("-----BEGIN ").any(|i| text[i..i + run(i, upper)].contains("PRIVATE KEY"))
        || is_jwt
        || after("glpat-").any(|i| run(i, key) >= 8)
        || after("npm_").any(|i| run(i, u8::is_ascii_alphanumeric) >= 12)
        || after("pypi-").any(|i| run(i, key) >= 12)
        || after("Bearer ").any(|i| run(i, |b| !b.is_ascii_whitespace()) >= 20)
        || after("bearer ").any(|i| run(i, |b| !b.is_ascii_whitespace()) >= 20)
        || has_dotenv_secret(text)
}

/// Catches `.env`-style `KEY=secret` assignments without flagging normal code or placeholders.
fn has_dotenv_secret(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = strip_gutter_line_number(line.trim());
        let trimmed = trimmed
            .strip_prefix("export")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map_or(trimmed, str::trim_start);
        if dotenv_pair_is_secret(trimmed) {
            return true;
        }
        // Also catch inline `KEY=secret` tokens (e.g. editor gutter line numbers in OCR).
        trimmed
            .split_whitespace()
            .any(|tok| tok.contains('=') && dotenv_pair_is_secret(tok))
    })
}

/// Strips an optional editor gutter line number prefix (e.g. `12 `, `12: `, `12| `) common in OCR.
fn strip_gutter_line_number(line: &str) -> &str {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 6 {
        return line;
    }
    let rest = &line[digits..];
    if let Some(after) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('|')) {
        let stripped = after.trim_start();
        if !stripped.is_empty() {
            return stripped;
        }
    } else if rest.starts_with(char::is_whitespace) {
        let stripped = rest.trim_start();
        if !stripped.is_empty() {
            return stripped;
        }
    }
    line
}

fn dotenv_pair_is_secret(segment: &str) -> bool {
    let Some((lhs, rhs)) = segment.split_once('=') else {
        return false;
    };
    if rhs.starts_with('=') {
        return false;
    }
    let name = lhs.trim_end();
    if name.is_empty()
        || !name.as_bytes()[0].is_ascii_uppercase()
        || !name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return false;
    }
    if !is_secret_env_name(name) {
        return false;
    }
    let rhs = rhs.trim_start();
    let val = if let Some(rest) = rhs.strip_prefix('"') {
        rest.split_once('"').map_or(rest, |(v, _)| v)
    } else if let Some(rest) = rhs.strip_prefix('\'') {
        rest.split_once('\'').map_or(rest, |(v, _)| v)
    } else {
        rhs.split(|c: char| c.is_whitespace() || c == '#')
            .next()
            .unwrap_or("")
            .trim_end_matches([',', ';'])
    };
    is_secret_env_value(val)
}

fn is_secret_env_name(name: &str) -> bool {
    if name == "KEY" {
        return true;
    }
    name.split('_').any(|seg| {
        matches!(
            seg,
            "SECRET"
                | "PASSWORD"
                | "PASSWD"
                | "TOKEN"
                | "APIKEY"
                | "PASSPHRASE"
                | "CREDENTIAL"
                | "CREDENTIALS"
                | "BEARER"
        )
    }) || name.ends_with("_KEY")
        && name.split('_').any(|seg| {
            matches!(
                seg,
                "API" | "ACCESS" | "PRIVATE" | "SIGNING" | "MASTER" | "ENCRYPTION" | "AUTH" | "JWT"
            )
        })
}

fn is_secret_env_value(val: &str) -> bool {
    if val.len() < 6 {
        return false;
    }
    if val.starts_with(['$', '<', '{', '(', '['])
        || val.contains("::")
        || val.contains("->")
        || val.contains('(')
        || val.contains(')')
    {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "changeme"
            | "placeholder"
            | "redacted"
            | "example"
            | "undefined"
            | "default"
            | "disabled"
            | "enabled"
    ) {
        return false;
    }
    let first = val.as_bytes()[0];
    if val.bytes().all(|b| b == first) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::looks_secret;

    #[test]
    fn looks_secret_catches_github_user_refresh_and_bearer_tokens() {
        assert!(looks_secret("token ghu_1234567890abcdef"));
        assert!(looks_secret("refresh ghr_1234567890abcdef"));
        assert!(looks_secret("Authorization: Bearer abcdefghij0123456789"));
        assert!(looks_secret(
            "Authorization: bearer abcdefghij0123456789xyz"
        ));
        // Below 20-byte non-whitespace threshold stays allowed.
        assert!(!looks_secret("Authorization: Bearer 1234567890123456789"));
        assert!(!looks_secret("Authorization: bearer short token here"));
        assert!(!looks_secret("The Bearer of good news arrived today"));
    }
}
