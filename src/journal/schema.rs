use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use super::{SYNTHETIC_BOOT, SYNTHETIC_DEVICE, TEXT_PROJECTION};
use crate::engine::Item;
use crate::ids::{Feeder, SourceId, SubmissionId, WorkspaceId, is_uuid, is_workspace_id};

const TEXT_LIMIT: usize = 256 * 1024;
const TEXT_ENCODED_LIMIT: usize = 512 * 1024;
const MAX_IMAGE_DIM: u64 = 16_384;
const MAX_IMAGE_BYTES: u64 = 4_194_304;

pub(crate) fn validate_submitted(value: &Value) -> Result<(), &'static str> {
    validate(value, true, "invalid_submitted_metadata")
}

pub(crate) fn validate_envelope(value: &Value) -> Result<(), &'static str> {
    validate(value, false, "invalid_envelope")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvelope<'a> {
    schema_version: u64,
    #[serde(default)]
    observation_id: Option<&'a str>,
    device_id: &'a str,
    #[serde(default)]
    device_sequence: Option<&'a str>,
    boot_id: &'a str,
    workspace_id: &'a str,
    #[serde(borrow)]
    adapter: RawAdapter<'a>,
    #[serde(borrow)]
    source: RawSource<'a>,
    #[serde(default, borrow)]
    item: Option<RawItem<'a>>,
    #[serde(borrow)]
    authorization: RawAuthorization<'a>,
    #[serde(borrow)]
    time: RawTime<'a>,
    trigger: Trigger,
    actor: Actor,
    capture_group_id: Option<&'a str>,
    temporal_relation: TemporalRelation,
    representations: Vec<serde::de::IgnoredAny>,
    modality_status: RawModalityStatus,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAdapter<'a> {
    name: &'a str,
    version: &'a str,
    submission_id: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSource<'a> {
    source_id: &'a str,
    kind: SourceKind,
    identity_method: IdentityMethod,
    approved_label: Option<&'a str>,
    approved_locator: Option<&'a str>,
    agent: RawAgent,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SourceKind {
    Agent,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdentityMethod {
    AgentFeeder,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    feeder: Feeder,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItem<'a> {
    #[serde(default, rename = "ref")]
    reference: Option<&'a str>,
    #[serde(default)]
    locator: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAuthorization<'a> {
    #[serde(default)]
    class: Option<&'a str>,
    policy_version: u64,
    policy_epoch: &'a str,
    session_epoch: &'a str,
    source_epoch: &'a str,
    #[serde(borrow)]
    grant_ids: Vec<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTime<'a> {
    wall_start: &'a str,
    wall_end: &'a str,
    monotonic_start_ns: &'a str,
    monotonic_end_ns: &'a str,
    clock_domain_id: &'a str,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Trigger {
    Focus,
    SourceChanged,
    Fallback,
    VisualTimer,
    Manual,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Actor {
    Unknown,
    OwnerExplicitAnnotation,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TemporalRelation {
    SingleModality,
    TimeAdjacent,
}

enum RawRepresentation<'a> {
    Text(RawTextRep<'a>),
    Image(RawImageRep<'a>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTextRep<'a> {
    #[expect(dead_code, reason = "dispatched by caller")]
    kind: &'a str,
    #[serde(default)]
    representation_id: Option<&'a str>,
    #[serde(default)]
    payload_id: Option<&'a str>,
    #[serde(borrow)]
    time: RawTime<'a>,
    projection_version: &'a str,
    #[serde(borrow)]
    quality: RawQuality<'a>,
    extent: TextExtent,
    approved_text_utf8_bytes: u64,
    editable_state: EditableState,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawImageRep<'a> {
    #[expect(dead_code, reason = "dispatched by caller")]
    kind: &'a str,
    #[serde(default)]
    representation_id: Option<&'a str>,
    #[serde(default)]
    payload_id: Option<&'a str>,
    #[serde(borrow)]
    time: RawTime<'a>,
    projection_version: &'a str,
    #[serde(borrow)]
    quality: RawQuality<'a>,
    extent: ImageExtent,
    mime_type: ImageMime,
    capture_mode: CaptureMode,
    review: Option<()>,
    original_width: u64,
    original_height: u64,
    stored_width: u64,
    stored_height: u64,
    encoded_bytes: u64,
    color_space: &'a str,
    crop_in_source_pixels: RawRect,
    opaque_masks_in_stored_pixels: Vec<RawRect>,
    source_scale: RawSourceScale,
}

fn parse_representations<'a>(
    root: &'a Map<String, Value>,
    error: &'static str,
) -> Result<Vec<RawRepresentation<'a>>, &'static str> {
    let raw_reps = root
        .get("representations")
        .and_then(Value::as_array)
        .ok_or(error)?;
    if !(1..=2).contains(&raw_reps.len()) {
        return Err(error);
    }
    let mut reps = Vec::with_capacity(raw_reps.len());
    for item in raw_reps {
        let kind = item
            .as_object()
            .and_then(|o| o.get("kind"))
            .and_then(Value::as_str)
            .ok_or(error)?;
        match kind {
            "text" => reps.push(RawRepresentation::Text(
                RawTextRep::deserialize(item).map_err(|_| error)?,
            )),
            "image" => reps.push(RawRepresentation::Image(
                RawImageRep::deserialize(item).map_err(|_| error)?,
            )),
            _ => return Err(error),
        }
    }
    Ok(reps)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuality<'a> {
    status: QualityStatus,
    #[serde(borrow)]
    reasons: Vec<&'a str>,
    redacted_regions: u64,
    limits_reached: Vec<LimitReached>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum QualityStatus {
    CompleteForExtent,
    Partial,
    Truncated,
    Redacted,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LimitReached {
    NodeCount,
    Depth,
    Time,
    TextBytes,
    ImagePixels,
    EncodedBytes,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TextExtent {
    ExplicitDocument,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EditableState {
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ImageExtent {
    WindowSurface,
    UserImage,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
enum ImageMime {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CaptureMode {
    AutomaticNative,
    UserProvided,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRect {
    x: u64,
    y: u64,
    width: u64,
    height: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSourceScale {
    reference_space: ReferenceSpace,
    pixels_per_unit_x: f64,
    pixels_per_unit_y: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReferenceSpace {
    WindowPoints,
    ImagePixels,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModalityStatus {
    text: ModalityState,
    image: ModalityState,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ModalityState {
    Available,
    NotEnabled,
    Suppressed,
    Failed,
}

fn validate(value: &Value, submitted: bool, error: &'static str) -> Result<(), &'static str> {
    // Reject-only fast check so text-only agent feeders report `agent_text_only` directly.
    if value["source"]["kind"] == "agent"
        && matches!(
            value["source"]["agent"]["feeder"].as_str(),
            Some("git" | "shell" | "transcript" | "codex" | "cursor")
        )
        && value["representations"]
            .as_array()
            .is_some_and(|r| r.iter().any(|r| r["kind"] == "image"))
    {
        return Err("agent_text_only");
    }

    let root = value.as_object().ok_or(error)?;
    check_required_and_writer_keys(root, submitted, error)?;

    let env = RawEnvelope::deserialize(value).map_err(|_| error)?;
    let _ = (env.trigger, env.actor);
    if env.schema_version != 1
        || !is_uuid(env.device_id)
        || !is_uuid(env.boot_id)
        || !is_workspace_id(env.workspace_id)
        || env.capture_group_id.is_some_and(|id| !is_uuid(id))
    {
        return Err(error);
    }
    if !submitted {
        let Some(obs_id) = env.observation_id else {
            return Err(error);
        };
        let Some(seq) = env.device_sequence else {
            return Err(error);
        };
        if !is_uuid(obs_id) || !is_decimal_shape(seq) {
            return Err(error);
        }
    }

    validate_adapter(&env.adapter, error)?;
    validate_source(&env.source, error)?;
    if let Some(item) = &env.item {
        validate_item(root, item, error)?;
    }
    validate_authorization(&env.authorization, submitted, error)?;
    validate_time_shape(&env.time, error)?;

    let _ = &env.representations;
    let representations = parse_representations(root, error)?;
    for rep in &representations {
        validate_representation_shape(rep, env.source.agent.feeder, submitted, error)?;
    }

    // Semantic and range checks (distinct error codes after structural validation).
    for field in [
        env.authorization.policy_epoch,
        env.authorization.source_epoch,
        env.authorization.session_epoch,
    ] {
        decimal(field)?;
    }
    i64::try_from(env.authorization.policy_version).map_err(|_| "integer_range")?;
    if let Some(sequence) = env.device_sequence {
        decimal(sequence)?;
    }
    let observed = interval(&env.time, env.boot_id)?;

    let mut present = BTreeSet::new();
    let mut times = Vec::with_capacity(2);
    for rep in &representations {
        let (modality, rep_time) = match rep {
            RawRepresentation::Text(t) => ("text", &t.time),
            RawRepresentation::Image(i) => ("image", &i.time),
        };
        if !present.insert(modality) {
            return Err("duplicate_modality");
        }
        let captured = interval(rep_time, env.boot_id)?;
        if captured.0 < observed.0 || captured.1 > observed.1 {
            return Err("representation_interval");
        }
        times.push(captured);
        if let RawRepresentation::Image(img) = rep {
            image_geometry(img)?;
        }
    }

    if env.source.agent.feeder == Feeder::Note
        && present.contains("image")
        && !present.contains("text")
    {
        return Err(error);
    }
    if (env.modality_status.text == ModalityState::Available) != present.contains("text")
        || (env.modality_status.image == ModalityState::Available) != present.contains("image")
    {
        return Err("modality_status_mismatch");
    }
    if representations.len() == 2 {
        if env.temporal_relation != TemporalRelation::TimeAdjacent
            || env.capture_group_id.is_none()
            || times[0].0.abs_diff(times[1].0) > 500_000_000
            || times[0].1.abs_diff(times[1].1) > 500_000_000
        {
            return Err("invalid_capture_pair");
        }
    } else if env.temporal_relation != TemporalRelation::SingleModality {
        return Err("invalid_capture_pair");
    }
    Ok(())
}

/// Checks exact presence/absence of nullable required keys and writer-owned keys
/// (since `serde` collapses missing keys into `Option::None`).
fn check_required_and_writer_keys(
    root: &Map<String, Value>,
    submitted: bool,
    error: &'static str,
) -> Result<(), &'static str> {
    if !root.contains_key("capture_group_id") {
        return Err(error);
    }
    let want_writer = !submitted;
    if root.contains_key("observation_id") != want_writer
        || root.contains_key("device_sequence") != want_writer
    {
        return Err(error);
    }
    let auth = root
        .get("authorization")
        .and_then(Value::as_object)
        .ok_or(error)?;
    if auth.contains_key("class") != want_writer {
        return Err(error);
    }
    let source = root.get("source").and_then(Value::as_object).ok_or(error)?;
    if !source.contains_key("approved_label") || !source.contains_key("approved_locator") {
        return Err(error);
    }
    let reps = root
        .get("representations")
        .and_then(Value::as_array)
        .ok_or(error)?;
    for rep in reps {
        let rep = rep.as_object().ok_or(error)?;
        if rep.contains_key("representation_id") != want_writer
            || rep.contains_key("payload_id") != want_writer
        {
            return Err(error);
        }
        if rep.get("kind").and_then(Value::as_str) == Some("image") && !rep.contains_key("review") {
            return Err(error);
        }
    }
    Ok(())
}

fn validate_adapter(adapter: &RawAdapter<'_>, error: &'static str) -> Result<(), &'static str> {
    if adapter.name.chars().count() > 80
        || adapter.version.chars().count() > 40
        || !is_uuid(adapter.submission_id)
    {
        return Err(error);
    }
    Ok(())
}

fn validate_source(source: &RawSource<'_>, error: &'static str) -> Result<(), &'static str> {
    let _ = (source.kind, source.identity_method, source.agent.feeder);
    if !is_uuid(source.source_id)
        || source
            .approved_label
            .is_some_and(|s| s.chars().count() > 300)
        || source
            .approved_locator
            .is_some_and(|s| s.chars().count() > 2048)
    {
        return Err(error);
    }
    Ok(())
}

fn validate_item(
    root: &Map<String, Value>,
    item: &RawItem<'_>,
    error: &'static str,
) -> Result<(), &'static str> {
    let raw = root["item"].as_object().ok_or(error)?;
    if raw.is_empty()
        || (raw.contains_key("ref") && item.reference.is_none())
        || (raw.contains_key("locator") && item.locator.is_none())
    {
        return Err(error);
    }
    if let Some(reference) = item.reference
        && (!(1..=200).contains(&reference.chars().count()) || reference.chars().any(is_control))
    {
        return Err(error);
    }
    if let Some(locator) = item.locator
        && (!(1..=512).contains(&locator.chars().count())
            || matches!(locator, "." | "..")
            || locator
                .chars()
                .any(|c| c == '/' || c == '\\' || is_control(c)))
    {
        return Err(error);
    }
    Ok(())
}

fn validate_authorization(
    auth: &RawAuthorization<'_>,
    submitted: bool,
    error: &'static str,
) -> Result<(), &'static str> {
    if !submitted && auth.class != Some("capture") {
        return Err(error);
    }
    if auth.policy_version < 1
        || !is_decimal_shape(auth.policy_epoch)
        || !is_decimal_shape(auth.session_epoch)
        || !is_decimal_shape(auth.source_epoch)
        || !(1..=8).contains(&auth.grant_ids.len())
    {
        return Err(error);
    }
    let mut seen = BTreeSet::new();
    for grant in &auth.grant_ids {
        if grant.chars().count() > 80 || !seen.insert(*grant) {
            return Err(error);
        }
    }
    Ok(())
}

fn validate_time_shape(time: &RawTime<'_>, error: &'static str) -> Result<(), &'static str> {
    wall_ns(time.wall_start).map_err(|_| error)?;
    wall_ns(time.wall_end).map_err(|_| error)?;
    if !is_decimal_shape(time.monotonic_start_ns)
        || !is_decimal_shape(time.monotonic_end_ns)
        || !is_uuid(time.clock_domain_id)
    {
        return Err(error);
    }
    Ok(())
}

fn validate_quality(quality: &RawQuality<'_>, error: &'static str) -> Result<(), &'static str> {
    let _ = (quality.status, quality.redacted_regions);
    if quality.reasons.len() > 32
        || quality.reasons.iter().any(|r| r.chars().count() > 80)
        || quality.limits_reached.len() > 16
    {
        return Err(error);
    }
    for limit in &quality.limits_reached {
        let _ = limit;
    }
    Ok(())
}

fn validate_representation_shape(
    rep: &RawRepresentation<'_>,
    feeder: Feeder,
    submitted: bool,
    error: &'static str,
) -> Result<(), &'static str> {
    match rep {
        RawRepresentation::Text(RawTextRep {
            representation_id,
            payload_id,
            time,
            projection_version,
            quality,
            extent,
            approved_text_utf8_bytes,
            editable_state,
            ..
        }) => {
            let _ = (extent, editable_state);
            if !submitted
                && (!representation_id.is_some_and(is_uuid) || !payload_id.is_some_and(is_uuid))
            {
                return Err(error);
            }
            validate_time_shape(time, error)?;
            validate_quality(quality, error)?;
            if !is_projection_version(projection_version)
                || !(1..=TEXT_LIMIT as u64).contains(approved_text_utf8_bytes)
            {
                return Err(error);
            }
        }
        RawRepresentation::Image(RawImageRep {
            representation_id,
            payload_id,
            time,
            projection_version,
            quality,
            extent,
            mime_type: _,
            capture_mode,
            review,
            original_width,
            original_height,
            stored_width,
            stored_height,
            encoded_bytes,
            color_space,
            crop_in_source_pixels,
            opaque_masks_in_stored_pixels,
            source_scale,
            ..
        }) => {
            let valid_feeder_variants = match feeder {
                Feeder::Window => {
                    *capture_mode == CaptureMode::AutomaticNative
                        && *extent == ImageExtent::WindowSurface
                        && source_scale.reference_space == ReferenceSpace::WindowPoints
                }
                Feeder::Note => {
                    *capture_mode == CaptureMode::UserProvided
                        && *extent == ImageExtent::UserImage
                        && source_scale.reference_space == ReferenceSpace::ImagePixels
                }
                _ => return Err("agent_text_only"),
            };
            if !valid_feeder_variants {
                return Err(error);
            }
            if !submitted
                && (!representation_id.is_some_and(is_uuid) || !payload_id.is_some_and(is_uuid))
            {
                return Err(error);
            }
            validate_time_shape(time, error)?;
            validate_quality(quality, error)?;
            if review.is_some()
                || !is_projection_version(projection_version)
                || *color_space != "sRGB"
                || !(1..=MAX_IMAGE_DIM).contains(original_width)
                || !(1..=MAX_IMAGE_DIM).contains(original_height)
                || !(1..=MAX_IMAGE_DIM).contains(stored_width)
                || !(1..=MAX_IMAGE_DIM).contains(stored_height)
                || !(1..=MAX_IMAGE_BYTES).contains(encoded_bytes)
                || crop_in_source_pixels.width < 1
                || crop_in_source_pixels.height < 1
                || opaque_masks_in_stored_pixels.len() > 128
                || opaque_masks_in_stored_pixels
                    .iter()
                    .any(|m| m.width < 1 || m.height < 1)
                || !valid_scale(source_scale)
            {
                return Err(error);
            }
        }
    }
    Ok(())
}

fn valid_scale(scale: &RawSourceScale) -> bool {
    let _ = scale.reference_space;
    let ok = |v: f64| v.is_finite() && v > 0.0 && v <= 16.0;
    ok(scale.pixels_per_unit_x) && ok(scale.pixels_per_unit_y)
}

fn is_decimal_shape(s: &str) -> bool {
    let b = s.as_bytes();
    b == b"0"
        || ((1..=19).contains(&b.len())
            && matches!(b[0], b'1'..=b'9')
            && b[1..].iter().all(u8::is_ascii_digit))
}

fn is_projection_version(s: &str) -> bool {
    let Some((name, ver)) = s.split_once('/') else {
        return false;
    };
    let (nb, vb) = (name.as_bytes(), ver.as_bytes());
    !nb.is_empty()
        && nb
            .iter()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !vb.is_empty()
        && matches!(vb[0], b'1'..=b'9')
        && vb[1..].iter().all(u8::is_ascii_digit)
}

fn is_control(c: char) -> bool {
    matches!(c, '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}')
}

fn decimal(value: &str) -> Result<i64, &'static str> {
    value
        .parse::<i64>()
        .ok()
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

fn interval(time: &RawTime<'_>, boot: &str) -> Result<(i64, i64), &'static str> {
    let start = decimal(time.monotonic_start_ns)?;
    let end = decimal(time.monotonic_end_ns)?;
    if end < start {
        return Err("invalid_monotonic_interval");
    }
    if time.clock_domain_id != boot {
        return Err("clock_domain_mismatch");
    }
    // Wall time can go backwards. Monotonic time orders and bounds acquisition.
    wall_ns(time.wall_start)?;
    wall_ns(time.wall_end)?;
    Ok((start, end))
}

fn image_geometry(rep: &RawImageRep<'_>) -> Result<(), &'static str> {
    let RawImageRep {
        mime_type,
        original_width,
        original_height,
        stored_width,
        stored_height,
        encoded_bytes,
        crop_in_source_pixels,
        opaque_masks_in_stored_pixels,
        ..
    } = rep;
    if original_width
        .checked_mul(*original_height)
        .is_none_or(|n| n > crate::appshot::MAX_ORIGINAL_PIXELS)
    {
        return Err("image_pixel_limit");
    }
    rectangle(crop_in_source_pixels, *original_width, *original_height)?;
    let max_edge = u64::from(crate::appshot::MAX_STORED_LONG_EDGE);
    if *stored_width > max_edge || *stored_height > max_edge {
        return Err("image_pixel_limit");
    }
    if *mime_type == ImageMime::Webp && *encoded_bytes > crate::appshot::MAX_WEBP_BYTES as u64 {
        return Err("image_pixel_limit");
    }
    if *stored_width > crop_in_source_pixels.width || *stored_height > crop_in_source_pixels.height
    {
        return Err("image_crop_dimensions");
    }
    for mask in opaque_masks_in_stored_pixels {
        rectangle(mask, *stored_width, *stored_height)?;
    }
    Ok(())
}

fn rectangle(rect: &RawRect, width: u64, height: u64) -> Result<(), &'static str> {
    if rect.x.checked_add(rect.width).is_none_or(|end| end > width)
        || rect
            .y
            .checked_add(rect.height)
            .is_none_or(|end| end > height)
    {
        return Err("image_rectangle_bounds");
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTextPayload<'a> {
    schema_version: u64,
    encoding: &'a str,
    stage: &'a str,
    offset_unit: &'a str,
    #[serde(borrow)]
    blocks: Vec<RawTextBlock<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTextBlock<'a> {
    block_id: &'a str,
    order: u64,
    role: TextRole,
    text: &'a str,
    visibility: TextVisibility,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TextRole {
    Heading,
    Paragraph,
    Code,
    Label,
    Message,
    Draft,
    Unknown,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TextVisibility {
    VisibleEstimate,
    VerticalLines,
    WindowText,
    Unknown,
}

fn text_value(bytes: &[u8]) -> Result<(TextValue, usize), &'static str> {
    if bytes.len() > TEXT_ENCODED_LIMIT {
        return Err("text_encoded_limit");
    }
    let value = TextValue(UniqueJson::from_slice(bytes)?);
    let payload = RawTextPayload::deserialize(&value.0).map_err(|_| "invalid_text_payload")?;
    if payload.schema_version != 1
        || payload.encoding != "UTF-8"
        || payload.stage != "approved_projection"
        || payload.offset_unit != "utf8_bytes"
        || !(1..=2000).contains(&payload.blocks.len())
    {
        return Err("invalid_text_payload");
    }
    let mut ids = BTreeSet::new();
    let mut previous_order = None;
    let mut utf8_bytes = 0usize;
    for block in &payload.blocks {
        let _ = (block.role, block.visibility);
        if block.block_id.chars().count() > 80 || block.text.is_empty() {
            return Err("invalid_text_payload");
        }
        if previous_order.is_some_and(|previous| block.order <= previous)
            || !ids.insert(block.block_id)
        {
            return Err("text_block_order");
        }
        previous_order = Some(block.order);
        utf8_bytes = utf8_bytes
            .checked_add(block.text.len())
            .ok_or("text_utf8_limit")?;
        if utf8_bytes > TEXT_LIMIT {
            return Err("text_utf8_limit");
        }
    }
    Ok((value, utf8_bytes))
}

pub(crate) fn text_utf8_bytes(bytes: &[u8]) -> Result<usize, &'static str> {
    text_value(bytes).map(|(_, count)| count)
}

/// Streaming `Deserialize` extractor for authenticated, write-validated text payloads.
/// Accumulates block text directly into a single `Zeroizing<String>` without allocating
/// an intermediate `Vec<TrustedTextBlock>`.
struct TrustedTextStream {
    body: Zeroizing<String>,
    blocks: usize,
    utf8_bytes: usize,
}

impl<'de> Deserialize<'de> for TrustedTextStream {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RootVisitor;
        impl<'de> Visitor<'de> for RootVisitor {
            type Value = TrustedTextStream;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("approved text payload object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut found: Option<TrustedTextStream> = None;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "blocks" {
                        if found.is_some() {
                            return Err(de::Error::duplicate_field("blocks"));
                        }
                        found = Some(map.next_value_seed(BlocksSeed)?);
                    } else {
                        let _ = map.next_value::<de::IgnoredAny>()?;
                    }
                }
                found.ok_or_else(|| de::Error::missing_field("blocks"))
            }
        }

        struct BlocksSeed;
        impl<'de> de::DeserializeSeed<'de> for BlocksSeed {
            type Value = TrustedTextStream;

            fn deserialize<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_seq(BlocksVisitor)
            }
        }

        struct BlocksVisitor;
        impl<'de> Visitor<'de> for BlocksVisitor {
            type Value = TrustedTextStream;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("blocks array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut acc = TrustedTextStream {
                    body: Zeroizing::new(String::new()),
                    blocks: 0,
                    utf8_bytes: 0,
                };
                while seq.next_element_seed(BlockIntoSeed(&mut acc))?.is_some() {}
                Ok(acc)
            }
        }

        struct BlockIntoSeed<'a>(&'a mut TrustedTextStream);
        impl<'de> de::DeserializeSeed<'de> for BlockIntoSeed<'_> {
            type Value = ();

            fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                deserializer.deserialize_map(BlockVisitor(self.0))
            }
        }

        struct BlockVisitor<'a>(&'a mut TrustedTextStream);
        impl<'de> Visitor<'de> for BlockVisitor<'_> {
            type Value = ();

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("text block object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                let mut saw_text = false;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "text" {
                        if saw_text {
                            return Err(de::Error::duplicate_field("text"));
                        }
                        map.next_value_seed(AppendTextSeed(self.0))?;
                        saw_text = true;
                    } else {
                        let _ = map.next_value::<de::IgnoredAny>()?;
                    }
                }
                if !saw_text {
                    return Err(de::Error::missing_field("text"));
                }
                Ok(())
            }
        }

        struct AppendTextSeed<'a>(&'a mut TrustedTextStream);
        impl<'de> de::DeserializeSeed<'de> for AppendTextSeed<'_> {
            type Value = ();

            fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                deserializer.deserialize_str(AppendTextVisitor(self.0))
            }
        }

        struct AppendTextVisitor<'a>(&'a mut TrustedTextStream);
        impl<'de> Visitor<'de> for AppendTextVisitor<'_> {
            type Value = ();

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("block text string")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
                let next_bytes = self
                    .0
                    .utf8_bytes
                    .checked_add(v.len())
                    .ok_or_else(|| de::Error::custom("text_utf8_limit"))?;
                if next_bytes > TEXT_LIMIT {
                    return Err(de::Error::custom("text_utf8_limit"));
                }
                if self.0.blocks > 0 {
                    self.0.body.push('\n');
                }
                self.0.body.push_str(v);
                self.0.utf8_bytes = next_bytes;
                self.0.blocks += 1;
                Ok(())
            }

            fn visit_string<E: de::Error>(self, mut v: String) -> Result<(), E> {
                let res = (|| {
                    let next_bytes = self
                        .0
                        .utf8_bytes
                        .checked_add(v.len())
                        .ok_or_else(|| de::Error::custom("text_utf8_limit"))?;
                    if next_bytes > TEXT_LIMIT {
                        return Err(de::Error::custom("text_utf8_limit"));
                    }
                    if self.0.blocks == 0 {
                        *self.0.body = std::mem::take(&mut v);
                    } else {
                        self.0.body.push('\n');
                        self.0.body.push_str(&v);
                    }
                    self.0.utf8_bytes = next_bytes;
                    self.0.blocks += 1;
                    Ok(())
                })();
                v.zeroize();
                res
            }
        }

        deserializer.deserialize_map(RootVisitor)
    }
}

/// Fast text extractor for authenticated, write-validated rows read back from SQLCipher.
pub(crate) fn text_body_trusted(bytes: &[u8]) -> Result<Zeroizing<String>, &'static str> {
    if bytes.len() > TEXT_ENCODED_LIMIT {
        return Err("text_encoded_limit");
    }
    let parsed: TrustedTextStream = serde_json::from_slice(bytes).map_err(|e| {
        if e.to_string().contains("text_utf8_limit") {
            "text_utf8_limit"
        } else {
            "invalid_text_payload"
        }
    })?;
    if parsed.blocks == 0 {
        return Err("invalid_text_payload");
    }
    Ok(parsed.body)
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

pub(crate) fn approved_text(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema_version": 1,
        "encoding": "UTF-8",
        "stage": "approved_projection",
        "offset_unit": "utf8_bytes",
        "blocks": [{
            "block_id": "b1",
            "order": 0,
            "role": "unknown",
            "text": text,
            "visibility": "window_text"
        }]
    }))
    .expect("approved text json")
}

/// Submitted metadata for an agent-feeder text observation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn agent_text_metadata(
    workspace: &WorkspaceId,
    source: &SourceId,
    feeder: Feeder,
    id: &SubmissionId,
    text_bytes: &[u8],
    item: &Item,
    wall_start: &str,
    wall_end: &str,
    mono_start: u64,
    mono_end: u64,
) -> Result<Value, &'static str> {
    let utf8_bytes = text_utf8_bytes(text_bytes)?;
    let captured = json!({
        "wall_start": wall_start,
        "wall_end": wall_end,
        "monotonic_start_ns": mono_start.to_string(),
        "monotonic_end_ns": mono_end.to_string(),
        "clock_domain_id": SYNTHETIC_BOOT
    });
    let grant = format!("agents-{}-text", feeder.id());
    let mut value = json!({
        "schema_version": 1,
        "device_id": SYNTHETIC_DEVICE,
        "boot_id": SYNTHETIC_BOOT,
        "workspace_id": workspace.as_str(),
        "adapter": {
            "name": "synthetic-runtime",
            "version": env!("CARGO_PKG_VERSION"),
            "submission_id": id.as_str()
        },
        "source": {
            "source_id": source.as_str(),
            "kind": "agent",
            "identity_method": "agent_feeder",
            "agent": {"feeder": feeder},
            "approved_label": null,
            "approved_locator": null
        },
        "authorization": {
            "policy_version": 1,
            "policy_epoch": "0",
            "session_epoch": "0",
            "source_epoch": "0",
            "grant_ids": [grant]
        },
        "time": captured,
        "trigger": "fallback",
        "actor": "unknown",
        "capture_group_id": null,
        "temporal_relation": "single_modality",
        "representations": [{
            "time": captured,
            "projection_version": TEXT_PROJECTION,
            "quality": {
                "status": "partial",
                "reasons": ["synthetic_projection"],
                "redacted_regions": 0,
                "limits_reached": []
            },
            "kind": "text",
            "extent": "explicit_document",
            "approved_text_utf8_bytes": utf8_bytes,
            "editable_state": "unknown"
        }],
        "modality_status": {"text": "available", "image": "not_enabled"}
    });
    if let Some(item) = item.json() {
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
