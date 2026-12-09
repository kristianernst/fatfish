//! One ingest line (schema v1): `v`, `feeder`, `text`, and an
//! optional `ref` and `locator`, at the top level or inside `item`, not both.
//! A git, shell, transcript, codex or cursor line may also carry `captured` at
//! the top level: a backfilled item keeps the time it happened. A line
//! with `gap: true` and only `v` and `feeder` records a coverage gap.

use serde_json::{Map, Value};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::ids::Feeder;

pub use super::secret::looks_secret;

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

    pub fn locator(&self) -> Option<&str> {
        self.locator.as_deref()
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

#[derive(Eq, PartialEq)]
pub struct Line {
    pub(super) feeder: Feeder,
    pub(super) text: Zeroizing<String>,
    pub(super) item: Item,
    /// When a backfilled commit happened; the engine checks it against its clock.
    pub(super) captured: Option<OffsetDateTime>,
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("feeder", &self.feeder)
            .field("text_len", &self.text.len())
            .field("item", &self.item)
            .field("captured", &self.captured)
            .finish()
    }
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
                        "locator" => ("item.locator", issue),
                        other => (other, issue),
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
        if text.as_bytes().contains(&0) {
            return Err(Reject {
                code: "field_invalid",
                field: Some(("text", Issue::Control)),
            });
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

    /// A line from an in-process feeder with an optional UTC `captured` time,
    /// validated by the exact same rules and secret gate as `Line::parse` without
    /// a JSON round-trip.
    pub fn with_captured(
        feeder: Feeder,
        text: Zeroizing<String>,
        reference: Option<&str>,
        locator: Option<&str>,
        captured: Option<OffsetDateTime>,
    ) -> Result<Self, Reject> {
        if captured.is_some() && matches!(feeder, Feeder::Note | Feeder::Window) {
            return Err("unknown_field".into());
        }
        let line = Self::new(feeder, text, reference, locator)?;
        let captured = captured.map(|at| at.to_offset(UtcOffset::UTC));
        Ok(Self { captured, ..line })
    }

    pub fn feeder(&self) -> Feeder {
        self.feeder
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn reference(&self) -> Option<&str> {
        self.item.reference()
    }

    pub fn locator(&self) -> Option<&str> {
        self.item.locator()
    }

    pub fn captured(&self) -> Option<OffsetDateTime> {
        self.captured
    }

    /// Approximate serialized size for batch capacity reservation.
    pub(super) fn approx_bytes(&self) -> usize {
        self.text
            .len()
            .saturating_add(self.item.reference().map_or(0, str::len))
            .saturating_add(self.item.locator().map_or(0, str::len))
            .saturating_add(64)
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

#[cfg(test)]
#[path = "tests/ingest_batch.rs"]
mod batch_tests;

#[cfg(test)]
mod tests {
    use zeroize::Zeroizing;

    use super::{Issue, Line};
    use crate::ids::Feeder;

    #[test]
    fn line_new_and_parse_reject_embedded_nul_bytes() {
        let err = Line::new(
            Feeder::Note,
            Zeroizing::new("hello\0world".to_owned()),
            None,
            None,
        )
        .expect_err("embedded NUL must be rejected");
        assert_eq!(err.code, "field_invalid");
        assert_eq!(err.field, Some(("text", Issue::Control)));

        let raw = br#"{"v":1,"feeder":"note","text":"hello\u0000world","item":{"locator":"repo"}}"#;
        let parsed_err = Line::parse(raw)
            .err()
            .expect("JSON NUL text must be rejected");
        assert_eq!(parsed_err.code, "field_invalid");
        assert_eq!(parsed_err.field, Some(("text", Issue::Control)));
    }
}
