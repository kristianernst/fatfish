use std::collections::BTreeSet;
use std::fmt;
use std::sync::LazyLock;

use jsonschema::Validator;
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use crate::policy::identity::SourceIdentity;
use crate::policy::ids::Modality;
use crate::runtime::sink::{AX_TEXT_PROJECTION, Submission, TEXT_ENCODING, TEXT_PROJECTION};

const OBSERVATION: &str = include_str!("../../contracts/m12/observation.schema.json");
const TEXT: &str = include_str!("../../contracts/text-payload.schema.json");
const WRITER_FIELDS: [&str; 5] = [
    "observation_id",
    "device_sequence",
    "representation_id",
    "payload_id",
    "class",
];
const TEXT_LIMIT: usize = 256 * 1024;
const TEXT_ENCODED_LIMIT: usize = 512 * 1024;

static SUBMITTED: LazyLock<Result<Validator, &'static str>> =
    LazyLock::new(|| compile(OBSERVATION, true));
static ENVELOPE: LazyLock<Result<Validator, &'static str>> =
    LazyLock::new(|| compile(OBSERVATION, false));
static TEXT_PAYLOAD: LazyLock<Result<Validator, &'static str>> =
    LazyLock::new(|| compile(TEXT, false));

fn compile(source: &str, submitted: bool) -> Result<Validator, &'static str> {
    let mut schema: Value = serde_json::from_str(source).map_err(|_| "schema_unavailable")?;
    if submitted {
        remove_writer_fields(&mut schema);
    }
    jsonschema::draft202012::options()
        .should_validate_formats(true)
        .should_ignore_unknown_formats(false)
        .build(&schema)
        .map_err(|_| "schema_unavailable")
}

// Traverse schema composition and definitions too; retain every other keyword.
fn remove_writer_fields(schema: &mut Value) {
    match schema {
        Value::Object(object) => {
            if let Some(Value::Object(properties)) = object.get_mut("properties") {
                for name in WRITER_FIELDS {
                    properties.remove(name);
                }
            }
            if let Some(Value::Array(required)) = object.get_mut("required") {
                required.retain(|name| {
                    !name
                        .as_str()
                        .is_some_and(|name| WRITER_FIELDS.contains(&name))
                });
            }
            for value in object.values_mut() {
                remove_writer_fields(value);
            }
        }
        Value::Array(array) => {
            for value in array {
                remove_writer_fields(value);
            }
        }
        _ => {}
    }
}

pub(crate) fn validate_submitted(value: &Value) -> Result<(), &'static str> {
    validate(value, &SUBMITTED, "invalid_submitted_metadata")
}

pub(crate) fn validate_envelope(value: &Value) -> Result<(), &'static str> {
    validate(value, &ENVELOPE, "invalid_envelope")
}

fn validate(
    value: &Value,
    schema: &Result<Validator, &'static str>,
    error: &'static str,
) -> Result<(), &'static str> {
    // Ahead of the schema, whose agent if/then would report only `error`. Reject-only.
    // `window` is the sole agent feeder permitted to carry paired appshot images (FAT-29).
    if value["source"]["kind"] == "agent"
        && value["source"]["agent"]["feeder"] != "window"
        && value["representations"]
            .as_array()
            .is_some_and(|r| r.iter().any(|r| r["kind"] == "image"))
    {
        return Err("agent_text_only");
    }
    if !schema.as_ref().map_err(|error| *error)?.is_valid(value) {
        return Err(error);
    }
    for field in ["policy_epoch", "source_epoch", "session_epoch"] {
        decimal(&value["authorization"][field])?;
    }
    value["authorization"]["policy_version"]
        .as_i64()
        .ok_or("integer_range")?;
    if let Some(sequence) = value.get("device_sequence") {
        decimal(sequence)?;
    }
    let boot = value["boot_id"].as_str().ok_or(error)?;
    let observed = interval(&value["time"], boot)?;
    let representations = value["representations"].as_array().ok_or(error)?;
    let kind = value["source"]["kind"].as_str().ok_or(error)?;
    let identity_method = match kind {
        "native" => "native_process_window",
        "browser" => "browser_sender_document",
        "editor" => "editor_resource",
        "agent" => "agent_feeder",
        _ => return Err(error),
    };
    if value["source"]["identity_method"] != identity_method {
        return Err("source_identity_mismatch");
    }
    let agent_feeder = value["source"]["agent"]["feeder"].as_str();
    let mut present = BTreeSet::new();
    let mut times = Vec::with_capacity(2);
    for representation in representations {
        let modality = representation["kind"].as_str().ok_or(error)?;
        if !present.insert(modality) {
            return Err("duplicate_modality");
        }
        let captured = interval(&representation["time"], boot)?;
        if captured.0 < observed.0 || captured.1 > observed.1 {
            return Err("representation_interval");
        }
        times.push(captured);
        if modality == "image" {
            image_geometry(representation, kind, agent_feeder)?;
        }
    }
    for modality in ["text", "image"] {
        if (value["modality_status"][modality] == "available") != present.contains(modality) {
            return Err("modality_status_mismatch");
        }
    }
    if representations.len() == 2 {
        if value["temporal_relation"] != "time_adjacent"
            || value["capture_group_id"].is_null()
            || times[0].0.abs_diff(times[1].0) > 500_000_000
            || times[0].1.abs_diff(times[1].1) > 500_000_000
        {
            return Err("invalid_capture_pair");
        }
    } else if value["temporal_relation"] != "single_modality" {
        return Err("invalid_capture_pair");
    }
    Ok(())
}

fn decimal(value: &Value) -> Result<i64, &'static str> {
    value
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value >= 0)
        .ok_or("integer_range")
}

pub(crate) fn wall_ns(value: &str) -> Result<i128, &'static str> {
    if !value.ends_with('Z') {
        return Err("invalid_wall_time");
    }
    OffsetDateTime::parse(value, &Rfc3339)
        .map(|value| value.unix_timestamp_nanos())
        .map_err(|_| "invalid_wall_time")
}

fn interval(value: &Value, boot: &str) -> Result<(i64, i64), &'static str> {
    let start = decimal(&value["monotonic_start_ns"])?;
    let end = decimal(&value["monotonic_end_ns"])?;
    if end < start {
        return Err("invalid_monotonic_interval");
    }
    if !value["clock_domain_id"]
        .as_str()
        .is_some_and(|domain| domain.eq_ignore_ascii_case(boot))
    {
        return Err("clock_domain_mismatch");
    }
    // Wall time can go backwards. Monotonic time orders and bounds acquisition.
    for field in ["wall_start", "wall_end"] {
        wall_ns(value[field].as_str().ok_or("invalid_wall_time")?)?;
    }
    Ok((start, end))
}

fn image_geometry(
    value: &Value,
    source_kind: &str,
    agent_feeder: Option<&str>,
) -> Result<(), &'static str> {
    let window_agent = source_kind == "agent" && agent_feeder == Some("window");
    if value["capture_mode"] == "automatic_native" && source_kind != "native" && !window_agent {
        return Err("automatic_image_source");
    }
    let width = unsigned(&value["original_width"])?;
    let height = unsigned(&value["original_height"])?;
    if width
        .checked_mul(height)
        .is_none_or(|n| n > crate::appshot::MAX_ORIGINAL_PIXELS)
    {
        return Err("image_pixel_limit");
    }
    rectangle(&value["crop_in_source_pixels"], width, height)?;
    let crop_w = unsigned(&value["crop_in_source_pixels"]["width"])?;
    let crop_h = unsigned(&value["crop_in_source_pixels"]["height"])?;
    let stored_width = unsigned(&value["stored_width"])?;
    let stored_height = unsigned(&value["stored_height"])?;
    let max_edge = u64::from(crate::appshot::MAX_STORED_LONG_EDGE);
    if stored_width > max_edge || stored_height > max_edge {
        return Err("image_pixel_limit");
    }
    let mime = value["mime_type"].as_str().unwrap_or("");
    let encoded_bytes = unsigned(&value["encoded_bytes"])?;
    match mime {
        "image/webp" => {
            if encoded_bytes > crate::appshot::MAX_WEBP_BYTES as u64 {
                return Err("image_pixel_limit");
            }
            if stored_width > crop_w || stored_height > crop_h {
                return Err("image_crop_dimensions");
            }
        }
        "image/png" => {
            if window_agent {
                if stored_width > crop_w || stored_height > crop_h {
                    return Err("image_crop_dimensions");
                }
            } else if stored_width != crop_w || stored_height != crop_h {
                return Err("image_crop_dimensions");
            }
        }
        _ => return Err("invalid_image_geometry"),
    }
    for mask in value["opaque_masks_in_stored_pixels"]
        .as_array()
        .ok_or("invalid_image_geometry")?
    {
        rectangle(mask, stored_width, stored_height)?;
    }
    Ok(())
}

fn unsigned(value: &Value) -> Result<u64, &'static str> {
    value.as_u64().ok_or("integer_range")
}

fn rectangle(value: &Value, width: u64, height: u64) -> Result<(), &'static str> {
    for (position, extent, bound) in [("x", "width", width), ("y", "height", height)] {
        if unsigned(&value[position])?
            .checked_add(unsigned(&value[extent])?)
            .is_none_or(|end| end > bound)
        {
            return Err("image_rectangle_bounds");
        }
    }
    Ok(())
}

struct TextValue(Value);

impl Drop for TextValue {
    fn drop(&mut self) {
        zeroize_json(&mut self.0);
    }
}

/// serde_json last-wins on duplicate keys; stored payload bytes keep every key.
struct UniqueJson(Value);

impl UniqueJson {
    fn from_slice(bytes: &[u8]) -> Result<Value, &'static str> {
        let mut deserializer = serde_json::Deserializer::from_slice(bytes);
        let UniqueJson(value) = UniqueJson::deserialize(&mut deserializer).map_err(Self::error)?;
        deserializer.end().map_err(|_| "invalid_text_payload")?;
        Ok(value)
    }

    fn error(error: serde_json::Error) -> &'static str {
        if error.to_string().contains("duplicate_json_key") {
            "duplicate_json_key"
        } else {
            "invalid_text_payload"
        }
    }
}

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueJsonVisitor)
    }
}

struct UniqueJsonVisitor;

impl<'de> Visitor<'de> for UniqueJsonVisitor {
    type Value = UniqueJson;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("json")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Bool(value)))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Number(value.into())))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Number(value.into())))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Ok(UniqueJson(
            serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number),
        ))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::String(value.into())))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::String(value)))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Null))
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(UniqueJson(Value::Null))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(UniqueJson(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(UniqueJson(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some((key, UniqueJson(value))) = map.next_entry()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom("duplicate_json_key"));
            }
            object.insert(key, value);
        }
        Ok(UniqueJson(Value::Object(object)))
    }
}

pub(crate) fn zeroize_json(value: &mut Value) {
    match value {
        Value::String(value) => value.zeroize(),
        Value::Array(array) => array.iter_mut().for_each(zeroize_json),
        Value::Object(object) => {
            for (mut key, mut value) in std::mem::take(object) {
                key.zeroize();
                zeroize_json(&mut value);
            }
        }
        _ => {}
    }
}

fn text_value(bytes: &[u8]) -> Result<(TextValue, usize), &'static str> {
    if bytes.len() > TEXT_ENCODED_LIMIT {
        return Err("text_encoded_limit");
    }
    let value = TextValue(UniqueJson::from_slice(bytes)?);
    if !TEXT_PAYLOAD
        .as_ref()
        .map_err(|error| *error)?
        .is_valid(&value.0)
    {
        return Err("invalid_text_payload");
    }
    let mut ids = BTreeSet::new();
    let mut previous_order = None;
    let mut utf8_bytes = 0usize;
    for block in value.0["blocks"].as_array().ok_or("invalid_text_payload")? {
        let order = unsigned(&block["order"])?;
        if previous_order.is_some_and(|previous| order <= previous)
            || !ids.insert(block["block_id"].as_str().ok_or("invalid_text_payload")?)
        {
            return Err("text_block_order");
        }
        previous_order = Some(order);
        utf8_bytes += block["text"].as_str().ok_or("invalid_text_payload")?.len();
        if utf8_bytes > TEXT_LIMIT {
            return Err("text_utf8_limit");
        }
    }
    Ok((value, utf8_bytes))
}

pub(crate) fn text_utf8_bytes(bytes: &[u8]) -> Result<usize, &'static str> {
    text_value(bytes).map(|(_, count)| count)
}

#[derive(Deserialize)]
struct TrustedTextPayload {
    blocks: Vec<TrustedTextBlock>,
}

#[derive(Deserialize)]
struct TrustedTextBlock {
    text: String,
}

impl Drop for TrustedTextBlock {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

/// Fast text extractor for authenticated, write-validated rows read back from SQLCipher.
/// Avoids compiling the Draft 2020-12 `jsonschema` validator on cold read processes.
pub(crate) fn text_body_trusted(bytes: &[u8]) -> Result<Zeroizing<String>, &'static str> {
    if bytes.len() > TEXT_ENCODED_LIMIT {
        return Err("text_encoded_limit");
    }
    let mut payload: TrustedTextPayload =
        serde_json::from_slice(bytes).map_err(|_| "invalid_text_payload")?;
    if payload.blocks.is_empty() {
        return Err("invalid_text_payload");
    }
    let mut utf8_bytes = 0usize;
    for block in &payload.blocks {
        utf8_bytes = utf8_bytes
            .checked_add(block.text.len())
            .ok_or("text_utf8_limit")?;
        if utf8_bytes > TEXT_LIMIT {
            return Err("text_utf8_limit");
        }
    }
    if payload.blocks.len() == 1 {
        return Ok(Zeroizing::new(std::mem::take(&mut payload.blocks[0].text)));
    }
    let mut body = Zeroizing::new(String::with_capacity(utf8_bytes + payload.blocks.len() - 1));
    for (index, block) in payload.blocks.iter().enumerate() {
        if index != 0 {
            body.push('\n');
        }
        body.push_str(&block.text);
    }
    Ok(body)
}

pub(crate) fn text_body(bytes: &[u8]) -> Result<Zeroizing<String>, &'static str> {
    let (value, count) = text_value(bytes)?;
    let blocks = value.0["blocks"].as_array().ok_or("invalid_text_payload")?;
    let mut body = Zeroizing::new(String::with_capacity(count + blocks.len() - 1));
    for (index, block) in blocks.iter().enumerate() {
        if index != 0 {
            body.push('\n');
        }
        body.push_str(block["text"].as_str().ok_or("invalid_text_payload")?);
    }
    Ok(body)
}

/// Submitted metadata for synthetic-text (`synthetic-runtime`) or ax-text (`live-ax`),
/// from a native window or an agent feeder.
pub(crate) fn from_runtime(submission: &Submission) -> Result<Value, &'static str> {
    let source_id = submission.source.as_str();
    let item = submission.item.json();
    if item.is_some() && !matches!(submission.identity, SourceIdentity::Agent { .. }) {
        return Err("runtime_item_unsupported");
    }
    let (source, extent) = match &submission.identity {
        SourceIdentity::Native {
            bundle_id,
            process_instance_id,
            window_token,
        } => (
            json!({
                "source_id": source_id,
                "kind": "native",
                "application": {"bundle_id": bundle_id, "process_instance_id": process_instance_id},
                "identity_method": "native_process_window",
                "source_token": window_token,
                "approved_label": null,
                "approved_locator": null
            }),
            "window_text",
        ),
        SourceIdentity::Agent { feeder } => (
            json!({
                "source_id": source_id,
                "kind": "agent",
                "identity_method": "agent_feeder",
                "agent": {"feeder": feeder},
                "approved_label": null,
                "approved_locator": null
            }),
            "explicit_document",
        ),
        _ => return Err("runtime_provenance_missing"),
    };
    if submission.modality != Modality::Text
        || submission.encoding != TEXT_ENCODING
        || (submission.projection_version != TEXT_PROJECTION
            && submission.projection_version != AX_TEXT_PROJECTION)
        // AX text is live native capture; an agent feeder never carries that provenance.
        || (submission.projection_version == AX_TEXT_PROJECTION
            && matches!(submission.identity, SourceIdentity::Agent { .. }))
    {
        return Err("runtime_projection_unsupported");
    }
    let (adapter_name, trigger, reason) = if submission.projection_version == AX_TEXT_PROJECTION {
        ("live-ax", "source_changed", "ax_window_text")
    } else {
        ("synthetic-runtime", "fallback", "synthetic_projection")
    };
    submission
        .identity
        .validate()
        .map_err(|_| "runtime_identity_invalid")?;
    let utf8_bytes = text_utf8_bytes(&submission.bytes)?;
    let quality_status = if submission.limits_reached.is_empty() {
        "partial"
    } else {
        "truncated"
    };
    let editable_state = if submission.projection_version == AX_TEXT_PROJECTION {
        "draft_unsubmitted"
    } else {
        "unknown"
    };
    let captured = json!({
        "wall_start": submission.wall_start_utc,
        "wall_end": submission.wall_end_utc,
        "monotonic_start_ns": submission.monotonic_start_ns.to_string(),
        "monotonic_end_ns": submission.monotonic_end_ns.to_string(),
        "clock_domain_id": submission.boot.as_str()
    });
    let mut value = json!({
        "schema_version": 1,
        "device_id": submission.device.as_str(),
        "boot_id": submission.boot.as_str(),
        "workspace_id": submission.workspace.as_str(),
        "adapter": {
            "name": adapter_name,
            "version": env!("CARGO_PKG_VERSION"),
            "submission_id": submission.id.as_str()
        },
        "source": source,
        "authorization": {
            "policy_version": 1,
            "policy_epoch": submission.epochs.policy.get().to_string(),
            "session_epoch": submission.epochs.session.get().to_string(),
            "source_epoch": submission.epochs.source.get().to_string(),
            "grant_ids": submission.grants.iter().map(|id| id.as_str()).collect::<Vec<_>>()
        },
        "time": captured,
        "trigger": trigger,
        "actor": "unknown",
        "capture_group_id": null,
        "temporal_relation": "single_modality",
        "representations": [{
            "time": captured,
            "projection_version": submission.projection_version,
            "quality": {
                "status": quality_status,
                "reasons": [reason],
                "redacted_regions": 0,
                "limits_reached": submission.limits_reached
            },
            "kind": "text",
            "extent": extent,
            "approved_text_utf8_bytes": utf8_bytes,
            "editable_state": editable_state
        }],
        "modality_status": {"text": "available", "image": "not_enabled"}
    });
    if let Some(item) = item {
        value["item"] = item;
    }
    if let Err(error) = validate_submitted(&value) {
        zeroize_json(&mut value);
        return Err(error);
    }
    Ok(value)
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
