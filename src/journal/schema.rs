use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use super::{SYNTHETIC_BOOT, SYNTHETIC_DEVICE, TEXT_PROJECTION};
use crate::engine::Item;
use crate::ids::{Feeder, SourceId, SubmissionId, WorkspaceId};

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
    #[serde(default, borrow)]
    application: Option<RawApplication<'a>>,
    identity_method: IdentityMethod,
    #[serde(default)]
    source_token: Option<&'a str>,
    approved_label: Option<&'a str>,
    approved_locator: Option<&'a str>,
    #[serde(default, borrow)]
    browser: Option<RawBrowser<'a>>,
    #[serde(default, borrow)]
    editor: Option<RawEditor<'a>>,
    #[serde(default)]
    agent: Option<RawAgent>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SourceKind {
    Native,
    Browser,
    Editor,
    Agent,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdentityMethod {
    NativeProcessWindow,
    BrowserSenderDocument,
    EditorResource,
    AgentFeeder,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApplication<'a> {
    bundle_id: &'a str,
    process_instance_id: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBrowser<'a> {
    profile_id: &'a str,
    tab_id: u64,
    document_id: &'a str,
    origin: &'a str,
    private_mode: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEditor<'a> {
    workspace_root_id: &'a str,
    resource_scheme: &'a str,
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
    #[serde(borrow)]
    review: Option<RawReview<'a>>,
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
    ViewportEstimate,
    WindowText,
    EditorVisibleLines,
    ExplicitDocument,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EditableState {
    NotEditable,
    DraftUnsubmitted,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ImageExtent {
    WindowSurface,
    BrowserViewportReviewed,
    ReviewedRegion,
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
    Reviewed,
    AutomaticNative,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReview<'a> {
    approved_at: &'a str,
    approval_id: &'a str,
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReferenceSpace {
    WindowPoints,
    BrowserCssPixels,
    SourcePixels,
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
    // Reject-only fast check so non-window agent feeders report `agent_text_only` directly.
    if value["source"]["kind"] == "agent"
        && value["source"]["agent"]["feeder"] != "window"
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
    validate_source(root, &env.source, error)?;
    if let Some(item) = &env.item {
        validate_item(root, item, error)?;
    }
    validate_authorization(&env.authorization, submitted, error)?;
    validate_time_shape(&env.time, error)?;

    let _ = &env.representations;
    let representations = parse_representations(root, error)?;
    for rep in &representations {
        validate_representation_shape(rep, submitted, error)?;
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
    let expected_method = match env.source.kind {
        SourceKind::Native => IdentityMethod::NativeProcessWindow,
        SourceKind::Browser => IdentityMethod::BrowserSenderDocument,
        SourceKind::Editor => IdentityMethod::EditorResource,
        SourceKind::Agent => IdentityMethod::AgentFeeder,
    };
    if env.source.identity_method != expected_method {
        return Err("source_identity_mismatch");
    }

    let agent_feeder = env.source.agent.as_ref().map(|a| a.feeder);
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
            image_geometry(img, env.source.kind, agent_feeder)?;
        }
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

fn validate_source(
    root: &Map<String, Value>,
    source: &RawSource<'_>,
    error: &'static str,
) -> Result<(), &'static str> {
    let raw = root["source"].as_object().ok_or(error)?;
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
    let has = |k: &str| raw.contains_key(k);
    match source.kind {
        SourceKind::Agent => {
            if has("application") || has("source_token") || has("browser") || has("editor") {
                return Err(error);
            }
            if source.agent.is_none() {
                return Err(error);
            }
        }
        SourceKind::Native | SourceKind::Browser | SourceKind::Editor => {
            if has("agent") {
                return Err(error);
            }
            let Some(app) = &source.application else {
                return Err(error);
            };
            let Some(token) = source.source_token else {
                return Err(error);
            };
            if !(1..=200).contains(&app.bundle_id.chars().count())
                || !(1..=128).contains(&app.process_instance_id.chars().count())
                || !(1..=200).contains(&token.chars().count())
            {
                return Err(error);
            }
            match source.kind {
                SourceKind::Browser => {
                    if has("editor") {
                        return Err(error);
                    }
                    let Some(browser) = &source.browser else {
                        return Err(error);
                    };
                    let _ = browser.tab_id;
                    if browser.private_mode
                        || browser.profile_id.chars().count() > 100
                        || browser.document_id.chars().count() > 100
                        || browser.origin.chars().count() > 300
                    {
                        return Err(error);
                    }
                }
                SourceKind::Editor => {
                    if has("browser") {
                        return Err(error);
                    }
                    let Some(editor) = &source.editor else {
                        return Err(error);
                    };
                    if editor.workspace_root_id.chars().count() > 100
                        || editor.resource_scheme != "file"
                    {
                        return Err(error);
                    }
                }
                SourceKind::Native => {
                    if has("browser") || has("editor") {
                        return Err(error);
                    }
                }
                SourceKind::Agent => unreachable!(),
            }
        }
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
            if !submitted
                && (!representation_id.is_some_and(is_uuid) || !payload_id.is_some_and(is_uuid))
            {
                return Err(error);
            }
            validate_time_shape(time, error)?;
            validate_quality(quality, error)?;
            if !is_projection_version(projection_version)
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
            match capture_mode {
                CaptureMode::Reviewed => {
                    let Some(rev) = review else {
                        return Err(error);
                    };
                    wall_ns(rev.approved_at).map_err(|_| error)?;
                    if !is_uuid(rev.approval_id) {
                        return Err(error);
                    }
                }
                CaptureMode::AutomaticNative => {
                    if review.is_some() || *extent != ImageExtent::WindowSurface {
                        return Err(error);
                    }
                }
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

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn is_workspace_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && matches!(b[0], b'a'..=b'z' | b'0'..=b'9')
        && b.iter()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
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
    if !time.clock_domain_id.eq_ignore_ascii_case(boot) {
        return Err("clock_domain_mismatch");
    }
    // Wall time can go backwards. Monotonic time orders and bounds acquisition.
    wall_ns(time.wall_start)?;
    wall_ns(time.wall_end)?;
    Ok((start, end))
}

fn image_geometry(
    rep: &RawImageRep<'_>,
    source_kind: SourceKind,
    agent_feeder: Option<Feeder>,
) -> Result<(), &'static str> {
    let RawImageRep {
        mime_type,
        capture_mode,
        original_width,
        original_height,
        stored_width,
        stored_height,
        encoded_bytes,
        crop_in_source_pixels,
        opaque_masks_in_stored_pixels,
        ..
    } = rep;
    let window_agent = source_kind == SourceKind::Agent && agent_feeder == Some(Feeder::Window);
    if *capture_mode == CaptureMode::AutomaticNative
        && source_kind != SourceKind::Native
        && !window_agent
    {
        return Err("automatic_image_source");
    }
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
    match mime_type {
        ImageMime::Webp => {
            if *encoded_bytes > crate::appshot::MAX_WEBP_BYTES as u64 {
                return Err("image_pixel_limit");
            }
            if *stored_width > crop_in_source_pixels.width
                || *stored_height > crop_in_source_pixels.height
            {
                return Err("image_crop_dimensions");
            }
        }
        ImageMime::Png => {
            if window_agent {
                if *stored_width > crop_in_source_pixels.width
                    || *stored_height > crop_in_source_pixels.height
                {
                    return Err("image_crop_dimensions");
                }
            } else if *stored_width != crop_in_source_pixels.width
                || *stored_height != crop_in_source_pixels.height
            {
                return Err("image_crop_dimensions");
            }
        }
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
