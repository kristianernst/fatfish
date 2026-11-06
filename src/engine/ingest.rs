//! One ingest line (schema v1, BRA-188): `v`, `feeder`, `text`, and an
//! optional `ref` and `locator`, at the top level or inside `item`, not both.
//! A git, shell, transcript or codex line may also carry `captured` at the top level
//! (BRA-238): a backfilled item keeps the time it happened. A line
//! with `gap: true` and only `v` and `feeder` records a coverage gap.

use serde_json::{Map, Value};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::policy::ids::Feeder;
use crate::runtime::sink::{Issue, Item};

const MAX_TEXT_BYTES: usize = 32 * 1024;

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
    let upper = |b: &u8| b.is_ascii_uppercase() || *b == b' ';
    [
        "ghp_",
        "gho_",
        "ghs_",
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
        || after("AIza").any(|i| run(i, key) >= 35)
        || after("-----BEGIN ").any(|i| text[i..i + run(i, upper)].contains("PRIVATE KEY"))
}
