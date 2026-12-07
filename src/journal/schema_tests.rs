use super::*;
use crate::policy::epoch::{Epochs, PolicyEpoch, SessionEpoch, SourceEpoch};
use crate::policy::identity::{EditorResource, Origin};
use crate::policy::ids::{
    BootId, DeviceId, Feeder, GrantId, RetentionClass, SourceId, SubmissionId, WorkspaceId,
};
use crate::runtime::adapter::approved_text;
use crate::runtime::sink::{Item, SYNTHETIC_BOOT, SYNTHETIC_DEVICE};

fn persisted() -> Value {
    serde_json::from_str(include_str!("../../examples/m12/observation-text.json")).unwrap()
}

fn submitted(mut value: Value) -> Value {
    let object = value.as_object_mut().unwrap();
    object.remove("observation_id");
    object.remove("device_sequence");
    object["authorization"]
        .as_object_mut()
        .unwrap()
        .remove("class");
    for representation in object["representations"].as_array_mut().unwrap() {
        let representation = representation.as_object_mut().unwrap();
        representation.remove("representation_id");
        representation.remove("payload_id");
    }
    value
}

fn paired() -> Value {
    serde_json::from_str(include_str!("../../examples/m12/observation-paired.json")).unwrap()
}

fn runtime_submission() -> Submission {
    Submission {
        id: SubmissionId::parse("00000000-0000-4000-8000-00000000000b").unwrap(),
        workspace: WorkspaceId::parse("personal").unwrap(),
        source: SourceId::parse("00000000-0000-4000-8000-000000000005").unwrap(),
        identity: SourceIdentity::Native {
            bundle_id: "dev.fatfish.fixture".into(),
            process_instance_id: "fixture-process-01".into(),
            window_token: "fixture-window-01".into(),
        },
        epochs: Epochs {
            policy: PolicyEpoch::ZERO,
            source: SourceEpoch::ZERO,
            session: SessionEpoch::ZERO,
        },
        grants: vec![GrantId::parse("example-native-text").unwrap()],
        retention: RetentionClass::Text,
        device: DeviceId::parse(SYNTHETIC_DEVICE).unwrap(),
        boot: BootId::parse(SYNTHETIC_BOOT).unwrap(),
        modality: Modality::Text,
        encoding: TEXT_ENCODING,
        projection_version: TEXT_PROJECTION,
        keyed_digest: [0; 32],
        wall_start_utc: "2026-09-15T10:00:00.100Z".into(),
        wall_end_utc: "2026-09-15T10:00:00.180Z".into(),
        monotonic_start_ns: 100_000_000,
        monotonic_end_ns: 180_000_000,
        bytes: approved_text("Dansk æøå\n日本語\n👩‍💻"),
        limits_reached: &[],
        item: Default::default(),
    }
}

#[test]
fn frozen_examples_validate_and_derive_the_submit_shape() {
    for value in [
        persisted(),
        paired(),
        serde_json::from_str(include_str!("../../examples/m12/observation-image.json")).unwrap(),
        serde_json::from_str(include_str!("../../examples/m12/observation-agent.json")).unwrap(),
    ] {
        assert_eq!(validate_envelope(&value), Ok(()));
        let submit = submitted(value);
        assert_eq!(validate_submitted(&submit), Ok(()));
        assert_eq!(validate_envelope(&submit), Err("invalid_envelope"));
    }
}

#[test]
fn derivation_removes_exactly_the_frozen_writer_properties_and_requirements() {
    let original: Value = serde_json::from_str(OBSERVATION).unwrap();
    let mut derived = original.clone();
    remove_writer_fields(&mut derived);
    let mut expected = original;
    let root = expected.as_object_mut().unwrap();
    for field in ["observation_id", "device_sequence"] {
        root["properties"].as_object_mut().unwrap().remove(field);
        root["required"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v != field);
    }
    let authorization = root["properties"]["authorization"].as_object_mut().unwrap();
    authorization["properties"]
        .as_object_mut()
        .unwrap()
        .remove("class");
    authorization["required"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v != "class");
    for shape in root["properties"]["representations"]["items"]["oneOf"]
        .as_array_mut()
        .unwrap()
    {
        for field in ["representation_id", "payload_id"] {
            shape["properties"].as_object_mut().unwrap().remove(field);
            shape["required"]
                .as_array_mut()
                .unwrap()
                .retain(|v| v != field);
        }
    }
    assert_eq!(derived, expected);
}

#[test]
fn derivation_handles_defs_references_and_all_of() {
    let source = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object", "additionalProperties": false,
        "properties": {"payload_id": {"type": "string"}, "body": {"$ref": "#/$defs/body"}},
        "required": ["payload_id", "body"],
        "$defs": {"body": {
            "type": "object", "additionalProperties": false,
            "properties": {"observation_id": {"type": "string"}, "kept": {"const": "yes"}},
            "allOf": [{"required": ["observation_id", "kept"]}]
        }}
    });
    let validator = compile(&source.to_string(), true).unwrap();
    assert!(validator.is_valid(&json!({"body": {"kept": "yes"}})));
    assert!(!validator.is_valid(&json!({"body": {"kept": "no"}})));
    assert!(!validator.is_valid(&json!({"body": {"kept": "yes", "observation_id": "x"}})));
    assert!(!validator.is_valid(&json!({"body": {"kept": "yes"}, "payload_id": "x"})));
}

#[test]
fn writer_fields_are_rejected_at_every_injection_site() {
    for field in WRITER_FIELDS {
        for pointer in ["", "/source", "/representations/0"] {
            let mut value = submitted(persisted());
            value.pointer_mut(pointer).unwrap()[field] =
                json!("00000000-0000-4000-8000-00000000000f");
            assert_eq!(
                validate_submitted(&value),
                Err("invalid_submitted_metadata")
            );
        }
    }
    let mut value = submitted(persisted());
    value["authorization"]["class"] = json!("capture");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
    value = submitted(persisted());
    value["digest_scheme_version"] = json!(1);
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
}

#[test]
fn formats_patterns_required_fields_and_nested_extras_are_enforced() {
    for (pointer, invalid) in [
        ("/device_id", json!("not-a-uuid")),
        ("/adapter/submission_id", json!("not-a-uuid")),
        ("/source/source_id", json!("not-a-uuid")),
        ("/capture_group_id", json!("not-a-uuid")),
        ("/workspace_id", json!("UPPERCASE")),
        ("/time/wall_start", json!("2026-02-30T10:00:00Z")),
        ("/time/wall_end", json!("2026-09-15T10:00:00+00:00")),
        ("/time/monotonic_start_ns", json!("01")),
        ("/representations/0/projection_version", json!("arbitrary")),
        ("/representations/0/extent", json!("whole_device")),
        ("/source/browser/private_mode", json!(true)),
        (
            "/authorization/grant_ids",
            json!(["duplicate", "duplicate"]),
        ),
    ] {
        let mut value = submitted(persisted());
        *value.pointer_mut(pointer).unwrap() = invalid;
        assert_eq!(
            validate_submitted(&value),
            Err("invalid_submitted_metadata"),
            "{pointer}"
        );
    }
    for pointer in [
        "/adapter",
        "/source/application",
        "/time",
        "/representations/0/quality",
    ] {
        let mut value = submitted(persisted());
        value.pointer_mut(pointer).unwrap()["unapproved"] = json!("sensitive-value");
        assert_eq!(
            validate_submitted(&value),
            Err("invalid_submitted_metadata")
        );
    }
    let mut value = submitted(persisted());
    value["source"].as_object_mut().unwrap().remove("browser");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
}

#[test]
fn checked_integer_ranges_and_monotonic_domains_are_enforced() {
    for pointer in [
        "/authorization/policy_epoch",
        "/authorization/source_epoch",
        "/authorization/session_epoch",
        "/time/monotonic_end_ns",
        "/representations/0/time/monotonic_end_ns",
        "/device_sequence",
    ] {
        let mut value = persisted();
        *value.pointer_mut(pointer).unwrap() = json!("9223372036854775808");
        assert_eq!(validate_envelope(&value), Err("integer_range"));
    }
    let mut value = submitted(persisted());
    value["time"]["monotonic_end_ns"] = json!("0");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_monotonic_interval")
    );
    value = submitted(persisted());
    value["representations"][0]["time"]["monotonic_end_ns"] = json!("1080000001");
    assert_eq!(validate_submitted(&value), Err("representation_interval"));
    for pointer in [
        "/time/clock_domain_id",
        "/representations/0/time/clock_domain_id",
    ] {
        value = submitted(persisted());
        *value.pointer_mut(pointer).unwrap() = json!(SYNTHETIC_DEVICE);
        assert_eq!(validate_submitted(&value), Err("clock_domain_mismatch"));
    }
}

/// FAIL-10: wall time may go backwards; monotonic bounds and schema checks still hold.
/// Recent order is a separate concern (BRA-241 captured-time order in journal::tests).
#[test]
fn wall_clock_rollback_does_not_change_monotonic_order() {
    let mut value = submitted(persisted());
    value["time"]["wall_end"] = json!("2026-09-11T07:15:00.000Z");
    value["representations"][0]["time"]["wall_end"] = value["time"]["wall_end"].clone();
    assert_eq!(validate_submitted(&value), Ok(()));
    assert_eq!(wall_ns("1970-01-01T00:00:00Z"), Ok(0));
    assert_eq!(wall_ns("1969-12-31T23:59:59.999999999Z"), Ok(-1));
    assert_eq!(wall_ns("2024-02-29T00:00:00Z").unwrap() % 1_000_000_000, 0);
    assert_eq!(wall_ns("2023-02-29T00:00:00Z"), Err("invalid_wall_time"));
    assert_eq!(
        wall_ns("2026-09-15T10:00:00+00:00"),
        Err("invalid_wall_time")
    );
}

#[test]
fn modality_presence_and_pairing_are_consistent() {
    let mut value = submitted(persisted());
    value["modality_status"]["image"] = json!("available");
    assert_eq!(validate_submitted(&value), Err("modality_status_mismatch"));
    value = submitted(persisted());
    let duplicate = value["representations"][0].clone();
    value["representations"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert_eq!(validate_submitted(&value), Err("duplicate_modality"));
    for (pointer, invalid) in [
        ("/temporal_relation", json!("single_modality")),
        ("/capture_group_id", Value::Null),
    ] {
        value = submitted(paired());
        *value.pointer_mut(pointer).unwrap() = invalid;
        assert_eq!(validate_submitted(&value), Err("invalid_capture_pair"));
    }
    value = submitted(paired());
    value["time"]["monotonic_end_ns"] = json!("2000000000");
    value["representations"][1]["time"]["monotonic_start_ns"] = json!("1500000001");
    value["representations"][1]["time"]["monotonic_end_ns"] = json!("1540000001");
    assert_eq!(validate_submitted(&value), Err("invalid_capture_pair"));
    value["representations"][1]["time"]["monotonic_start_ns"] = json!("1500000000");
    value["representations"][1]["time"]["monotonic_end_ns"] = json!("1540000000");
    assert_eq!(validate_submitted(&value), Ok(()));
}

#[test]
fn image_geometry_is_checked_without_trusting_dimensions_or_source_kind() {
    for (pointer, invalid, error) in [
        (
            "/crop_in_source_pixels/x",
            json!(u64::MAX),
            "image_rectangle_bounds",
        ),
        ("/stored_width", json!(999), "image_crop_dimensions"),
        (
            "/opaque_masks_in_stored_pixels/0/x",
            json!(751),
            "image_rectangle_bounds",
        ),
    ] {
        let mut value = submitted(paired());
        *value["representations"][1].pointer_mut(pointer).unwrap() = invalid;
        assert_eq!(validate_submitted(&value), Err(error));
    }
    // Retina 33_177_600 px cap: 16384 * 4096 exceeds limit, while 7680 * 4320 fits.
    let mut over = submitted(paired());
    over["representations"][1]["original_width"] = json!(16384);
    over["representations"][1]["original_height"] = json!(4096);
    assert_eq!(validate_submitted(&over), Err("image_pixel_limit"));

    let mut value = submitted(paired());
    value["source"] = persisted()["source"].clone();
    value["representations"][1]["capture_mode"] = json!("automatic_native");
    value["representations"][1]["extent"] = json!("window_surface");
    value["representations"][1]["review"] = Value::Null;
    assert_eq!(validate_submitted(&value), Err("automatic_image_source"));
    value = submitted(paired());
    value["source"]["identity_method"] = json!("editor_resource");
    assert_eq!(validate_submitted(&value), Err("source_identity_mismatch"));
}

fn two_blocks() -> Value {
    let mut payload: Value = serde_json::from_slice(&approved_text("first\n  line")).unwrap();
    let mut second = payload["blocks"][0].clone();
    second["block_id"] = json!("b2");
    second["order"] = json!(10);
    second["text"] = json!("æøå 日本語 👩‍💻");
    payload["blocks"].as_array_mut().unwrap().push(second);
    payload
}

#[test]
fn text_projection_preserves_order_unicode_and_byte_counts() {
    let payload = two_blocks();
    let encoded = serde_json::to_vec(&payload).unwrap();
    let expected = "first\n  line\næøå 日本語 👩‍💻";
    assert_eq!(text_body(&encoded).unwrap().as_str(), expected);
    assert_eq!(text_utf8_bytes(&encoded), Ok(expected.len() - 1));
    assert!(encoded.len() > expected.len());
}

#[test]
fn text_rejects_schema_violations_duplicates_and_disordered_blocks() {
    for (pointer, invalid, error) in [
        ("/stage", json!("raw"), "invalid_text_payload"),
        ("/offset_unit", json!("utf16"), "invalid_text_payload"),
        ("/blocks/0/text", json!(""), "invalid_text_payload"),
        (
            "/blocks/0/role",
            json!("credential"),
            "invalid_text_payload",
        ),
        ("/blocks/1/block_id", json!("b1"), "text_block_order"),
        ("/blocks/1/order", json!(0), "text_block_order"),
    ] {
        let mut payload = two_blocks();
        *payload.pointer_mut(pointer).unwrap() = invalid;
        assert_eq!(
            text_body(&serde_json::to_vec(&payload).unwrap()).unwrap_err(),
            error
        );
    }
    let mut payload = two_blocks();
    payload["blocks"][0]["unapproved"] = json!("sensitive-value");
    assert_eq!(
        text_body(&serde_json::to_vec(&payload).unwrap()).unwrap_err(),
        "invalid_text_payload"
    );
    assert_eq!(text_body(b"\xff").unwrap_err(), "invalid_text_payload");
    assert_eq!(text_body(b"{").unwrap_err(), "invalid_text_payload");
}

#[test]
fn text_limits_count_utf8_bytes_across_blocks_and_encoded_bytes_separately() {
    for text in ["a".repeat(TEXT_LIMIT), "😀".repeat(TEXT_LIMIT / 4)] {
        let encoded = approved_text(&text);
        assert_eq!(text_utf8_bytes(&encoded), Ok(TEXT_LIMIT));
        assert_eq!(text_body(&encoded).unwrap().as_str(), text);
    }
    assert_eq!(
        text_utf8_bytes(&approved_text(&"😀".repeat(TEXT_LIMIT / 4 + 1))),
        Err("text_utf8_limit")
    );
    let mut payload = two_blocks();
    payload["blocks"][0]["text"] = json!("a".repeat(TEXT_LIMIT));
    assert_eq!(
        text_utf8_bytes(&serde_json::to_vec(&payload).unwrap()),
        Err("text_utf8_limit")
    );
    let mut encoded = approved_text("one");
    encoded.resize(TEXT_ENCODED_LIMIT, b' ');
    assert_eq!(text_utf8_bytes(&encoded), Ok(3));
    encoded.push(b' ');
    assert_eq!(text_utf8_bytes(&encoded), Err("text_encoded_limit"));
}

fn duplicate_text_key_payload(hidden: &str, visible: &str) -> Vec<u8> {
    format!(
        r#"{{"schema_version":1,"encoding":"UTF-8","stage":"approved_projection","offset_unit":"utf8_bytes","blocks":[{{"block_id":"b1","order":0,"role":"code","text":"{hidden}","text":"{visible}","visibility":"window_text"}}]}}"#
    )
    .into_bytes()
}

#[test]
fn text_rejects_duplicate_json_keys_instead_of_last_wins() {
    let hidden = "a".repeat(300_000);
    let encoded = duplicate_text_key_payload(&hidden, "short");
    let last_wins: Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(last_wins["blocks"][0]["text"], "short");
    assert!(encoded.len() > TEXT_LIMIT);
    assert!(hidden.len() > TEXT_LIMIT);
    assert_eq!(text_utf8_bytes(&encoded), Err("duplicate_json_key"));
    assert_eq!(text_body(&encoded).unwrap_err(), "duplicate_json_key");
    assert_eq!(
        text_utf8_bytes(&duplicate_text_key_payload("aa", "bb")),
        Err("duplicate_json_key")
    );
}

#[test]
fn runtime_projection_copies_native_provenance_and_rejects_missing_adapter_metadata() {
    let mut submission = runtime_submission();
    let value = from_runtime(&submission).unwrap();
    assert_eq!(validate_submitted(&value), Ok(()));
    assert_eq!(value["source"]["source_token"], "fixture-window-01");
    assert_eq!(value["adapter"]["submission_id"], submission.id.as_str());
    assert_eq!(
        value["authorization"]["grant_ids"],
        json!(["example-native-text"])
    );
    assert_eq!(
        value["representations"][0]["approved_text_utf8_bytes"],
        "Dansk æøå\n日本語\n👩‍💻".len()
    );
    assert!(value.get("observation_id").is_none());
    assert!(value["authorization"].get("class").is_none());
    assert!(value["representations"][0].get("payload_id").is_none());
    submission.identity = SourceIdentity::Browser {
        profile_id: "fixture-profile".into(),
        tab_id: 7,
        origin: Origin::parse("https://example.test").unwrap(),
        document_id: "fixture-document".into(),
        path: "/".into(),
        private_mode: false,
    };
    assert_eq!(from_runtime(&submission), Err("runtime_provenance_missing"));
    submission.identity = SourceIdentity::Editor {
        workspace_root_id: "fixture-root".into(),
        resource: EditorResource::CanonicalFile("/fixture/example.rs".into()),
    };
    assert_eq!(from_runtime(&submission), Err("runtime_provenance_missing"));
    submission = runtime_submission();
    submission.modality = Modality::Image;
    assert_eq!(
        from_runtime(&submission),
        Err("runtime_projection_unsupported")
    );
    submission = runtime_submission();
    submission.projection_version = AX_TEXT_PROJECTION;
    submission.limits_reached = &["time"];
    let ax = from_runtime(&submission).unwrap();
    assert_eq!(validate_submitted(&ax), Ok(()));
    assert_eq!(ax["adapter"]["name"], "live-ax");
    assert_eq!(ax["trigger"], "source_changed");
    assert_eq!(ax["representations"][0]["quality"]["status"], "truncated");
    assert_eq!(
        ax["representations"][0]["editable_state"],
        "draft_unsubmitted"
    );
}

#[test]
fn agent_feeder_projects_an_honest_agent_source_without_native_fields() {
    let mut submission = runtime_submission();
    submission.identity = SourceIdentity::Agent {
        feeder: Feeder::Note,
    };
    let value = from_runtime(&submission).unwrap();
    assert_eq!(validate_submitted(&value), Ok(()));
    assert_eq!(
        value["source"],
        json!({"source_id": submission.source.as_str(), "kind": "agent",
            "identity_method": "agent_feeder", "agent": {"feeder": "note"},
            "approved_label": null, "approved_locator": null})
    );
    assert_eq!(value["representations"][0]["extent"], "explicit_document");
    for (field, bad) in [
        ("application", json!({"bundle_id": "b"})),
        ("source_token", json!("w1")),
        ("agent", json!({"feeder": "mail"})),
        ("identity_method", json!("native_process_window")),
    ] {
        let mut wrong = value.clone();
        wrong["source"][field] = bad;
        assert!(validate_submitted(&wrong).is_err(), "{field}");
    }
    let mut native = from_runtime(&runtime_submission()).unwrap();
    native["source"]["agent"] = json!({"feeder": "git"});
    assert!(validate_submitted(&native).is_err());
    let source = native["source"].as_object_mut().unwrap();
    source.remove("agent");
    source.remove("application");
    assert!(validate_submitted(&native).is_err());
    submission.projection_version = AX_TEXT_PROJECTION;
    let ax = from_runtime(&submission);
    assert_eq!(ax, Err("runtime_projection_unsupported"));
    let mut image: Value =
        serde_json::from_str(include_str!("../../examples/m12/observation-image.json")).unwrap();
    assert_eq!(validate_envelope(&image), Ok(()));
    image["source"] = value["source"].clone();
    assert_eq!(validate_envelope(&image), Err("agent_text_only"));
}

#[test]
fn explicit_editor_metadata_uses_the_same_schema_boundary() {
    let mut value = submitted(persisted());
    let source = value["source"].as_object_mut().unwrap();
    source.remove("browser");
    source.insert("kind".into(), json!("editor"));
    source.insert("identity_method".into(), json!("editor_resource"));
    source.insert(
        "editor".into(),
        json!({"workspace_root_id": "fixture-root", "resource_scheme": "file"}),
    );
    value["representations"][0]["extent"] = json!("editor_visible_lines");
    assert_eq!(validate_submitted(&value), Ok(()));
    value["source"]["editor"]["resource_scheme"] = json!("untitled");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
}

#[test]
fn app_owned_parsed_text_strings_are_zeroized() {
    let mut value = json!({"sensitive-key": [{"text": "synthetic private text"}]});
    zeroize_json(&mut value);
    assert_eq!(value, json!({}));
}

#[test]
fn only_agent_sources_carry_an_item() {
    let mut submission = runtime_submission();
    submission.item = Item::new(Some("a1b2c3"), None).unwrap();
    assert_eq!(from_runtime(&submission), Err("runtime_item_unsupported"));
}

#[test]
fn text_body_trusted_matches_validated_payloads_and_enforces_bounds() {
    let single = approved_text("hello trusted");
    assert_eq!(
        text_body_trusted(&single).unwrap().as_str(),
        text_body(&single).unwrap().as_str()
    );
    let multi = serde_json::to_vec(&two_blocks()).unwrap();
    assert_eq!(
        text_body_trusted(&multi).unwrap().as_str(),
        text_body(&multi).unwrap().as_str()
    );
    assert_eq!(
        text_body_trusted(br#"{"blocks":[]}"#).unwrap_err(),
        "invalid_text_payload"
    );
    assert_eq!(text_body_trusted(b"{").unwrap_err(), "invalid_text_payload");
    let over = approved_text(&"a".repeat(TEXT_LIMIT + 1));
    assert_eq!(text_body_trusted(&over).unwrap_err(), "text_utf8_limit");
}
