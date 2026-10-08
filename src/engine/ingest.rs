//! One ingest line (schema v1, BRA-188): `v`, `feeder`, `text`, and an
//! optional `ref` and `locator`, at the top level or inside `item`, not both.

use serde_json::{Map, Value};
use zeroize::Zeroizing;

use crate::policy::ids::Feeder;
use crate::runtime::sink::Item;

const MAX_TEXT_BYTES: usize = 32 * 1024;

pub struct Line {
    pub(super) feeder: Feeder,
    pub(super) text: Zeroizing<String>,
    pub(super) item: Item,
}

impl Line {
    /// One stdin line; the error is its rejection code.
    pub fn parse(raw: &[u8]) -> Result<Self, &'static str> {
        let Ok(Value::Object(mut line)) = serde_json::from_slice(raw) else {
            return Err("invalid_json");
        };
        let item = match line.remove("item") {
            None => None,
            Some(Value::Object(item)) => Some(item),
            Some(_) => return Err("invalid_json"),
        };
        let known = |map: &Map<String, Value>, keys: &[&str]| {
            map.keys().all(|k| keys.contains(&k.as_str()))
        };
        let top = if item.is_some() {
            &["v", "feeder", "text"][..]
        } else {
            &["v", "feeder", "text", "ref", "locator"]
        };
        if !known(&line, top)
            || item
                .as_ref()
                .is_some_and(|item| !known(item, &["ref", "locator"]))
        {
            return Err("unknown_field");
        }
        if line.get("v") != Some(&Value::from(1)) {
            return Err("unsupported_version");
        }
        let feeder = match line.get("feeder").and_then(Value::as_str) {
            Some("git") => Feeder::Git,
            Some("note") => Feeder::Note,
            _ => return Err("unknown_feeder"),
        };
        let text = match line.remove("text") {
            Some(Value::String(text)) => Zeroizing::new(text),
            None => return Err("empty_text"),
            Some(_) => return Err("invalid_json"),
        };
        // An item holds at least one of ref and locator.
        if item.as_ref().is_some_and(Map::is_empty) {
            return Err("field_invalid");
        }
        let fields = item.as_ref().unwrap_or(&line);
        let field = |name| match fields.get(name) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.as_str())),
            Some(_) => Err("invalid_json"),
        };
        Self::new(feeder, text, field("ref")?, field("locator")?)
    }

    /// A line from flags (`--feeder note --text`), checked like a stdin line.
    pub fn new(
        feeder: Feeder,
        text: Zeroizing<String>,
        reference: Option<&str>,
        locator: Option<&str>,
    ) -> Result<Self, &'static str> {
        if text.is_empty() {
            return Err("empty_text");
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err("text_too_large");
        }
        let item = Item::new(reference, locator)?;
        if [Some(text.as_str()), reference, locator]
            .into_iter()
            .flatten()
            .any(looks_secret)
        {
            return Err("secret_detected");
        }
        Ok(Self { feeder, text, item })
    }
}

/// The plan's secret gate: such a line is rejected, never redacted.
fn looks_secret(text: &str) -> bool {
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
