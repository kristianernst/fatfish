use super::*;

fn persisted() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/journal/observation-agent.json"
    ))
    .unwrap()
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
    json!({
        "schema_version": 1,
        "observation_id": "00000000-0000-4000-8000-000000000032",
        "device_id": SYNTHETIC_DEVICE,
        "device_sequence": "3",
        "boot_id": SYNTHETIC_BOOT,
        "workspace_id": "agents",
        "adapter": {
            "name": "appshot-window",
            "version": "0.1.0-spec",
            "submission_id": "00000000-0000-4000-8000-000000000033"
        },
        "source": {
            "source_id": "00000000-0000-4000-8000-000000000005",
            "kind": "agent",
            "identity_method": "agent_feeder",
            "agent": {"feeder": "window"},
            "approved_label": null,
            "approved_locator": null
        },
        "authorization": {
            "class": "capture",
            "policy_version": 1,
            "policy_epoch": "4",
            "session_epoch": "2",
            "source_epoch": "7",
            "grant_ids": ["agents-window-text"]
        },
        "time": {
            "wall_start": "2026-09-11T08:15:00.100Z",
            "wall_end": "2026-09-11T08:15:00.180Z",
            "monotonic_start_ns": "1000000000",
            "monotonic_end_ns": "1080000000",
            "clock_domain_id": SYNTHETIC_BOOT
        },
        "trigger": "source_changed",
        "actor": "unknown",
        "capture_group_id": "00000000-0000-4000-8000-000000000034",
        "temporal_relation": "time_adjacent",
        "representations": [
            {
                "representation_id": "00000000-0000-4000-8000-000000000035",
                "payload_id": "00000000-0000-4000-8000-000000000014",
                "time": {
                    "wall_start": "2026-09-11T08:15:00.100Z",
                    "wall_end": "2026-09-11T08:15:00.140Z",
                    "monotonic_start_ns": "1000000000",
                    "monotonic_end_ns": "1040000000",
                    "clock_domain_id": SYNTHETIC_BOOT
                },
                "projection_version": "synthetic-text/1",
                "quality": {
                    "status": "complete_for_extent",
                    "reasons": [],
                    "redacted_regions": 0,
                    "limits_reached": []
                },
                "kind": "text",
                "extent": "explicit_document",
                "approved_text_utf8_bytes": 125,
                "editable_state": "unknown"
            },
            {
                "representation_id": "00000000-0000-4000-8000-000000000020",
                "payload_id": "00000000-0000-4000-8000-000000000015",
                "time": {
                    "wall_start": "2026-09-11T08:15:00.140Z",
                    "wall_end": "2026-09-11T08:15:00.180Z",
                    "monotonic_start_ns": "1040000000",
                    "monotonic_end_ns": "1080000000",
                    "clock_domain_id": SYNTHETIC_BOOT
                },
                "projection_version": "window-png/1",
                "quality": {
                    "status": "redacted",
                    "reasons": ["ax_secure_text_field"],
                    "redacted_regions": 1,
                    "limits_reached": []
                },
                "kind": "image",
                "extent": "window_surface",
                "mime_type": "image/png",
                "capture_mode": "automatic_native",
                "review": null,
                "original_width": 1280,
                "original_height": 800,
                "stored_width": 1000,
                "stored_height": 600,
                "encoded_bytes": 27968,
                "color_space": "sRGB",
                "crop_in_source_pixels": {
                    "x": 140,
                    "y": 100,
                    "width": 1000,
                    "height": 600
                },
                "opaque_masks_in_stored_pixels": [
                    {"x": 750, "y": 0, "width": 250, "height": 80}
                ],
                "source_scale": {
                    "reference_space": "window_points",
                    "pixels_per_unit_x": 2.0,
                    "pixels_per_unit_y": 2.0
                }
            }
        ],
        "modality_status": {"text": "available", "image": "available"}
    })
}

#[test]
fn agent_examples_validate_and_non_agent_write_paths_are_rejected() {
    for value in [persisted(), paired()] {
        assert_eq!(validate_envelope(&value), Ok(()));
        let submit = submitted(value);
        assert_eq!(validate_submitted(&submit), Ok(()));
        assert_eq!(validate_envelope(&submit), Err("invalid_envelope"));
    }
    // Legacy native, browser, and editor fixtures are rejected on the write path.
    for raw in [
        include_str!("../../tests/fixtures/journal/observation-text.json"),
        include_str!("../../tests/fixtures/journal/observation-paired.json"),
        include_str!("../../tests/fixtures/journal/observation-image.json"),
    ] {
        let value: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(validate_envelope(&value), Err("invalid_envelope"));
        assert_eq!(
            validate_submitted(&submitted(value)),
            Err("invalid_submitted_metadata")
        );
    }
}

#[test]
fn writer_fields_are_rejected_at_every_injection_site() {
    for field in [
        "observation_id",
        "device_sequence",
        "representation_id",
        "payload_id",
        "class",
    ] {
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
        ("/device_id", json!("00000000-0000-4000-8000-00000000000A")),
        ("/adapter/submission_id", json!("not-a-uuid")),
        ("/source/source_id", json!("not-a-uuid")),
        ("/capture_group_id", json!("not-a-uuid")),
        ("/workspace_id", json!("UPPERCASE")),
        ("/workspace_id", json!("-leading-dash")),
        ("/workspace_id", json!("_leading_underscore")),
        ("/time/wall_start", json!("2026-02-30T10:00:00Z")),
        ("/time/wall_end", json!("2026-09-15T10:00:00+00:00")),
        ("/time/monotonic_start_ns", json!("01")),
        ("/representations/0/projection_version", json!("arbitrary")),
        ("/representations/0/extent", json!("whole_device")),
        ("/source/agent/feeder", json!("mail")),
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
    for pointer in ["/adapter", "/source", "/time", "/representations/0/quality"] {
        let mut value = submitted(persisted());
        value.pointer_mut(pointer).unwrap()["unapproved"] = json!("sensitive-value");
        assert_eq!(
            validate_submitted(&value),
            Err("invalid_submitted_metadata")
        );
    }
    let mut value = submitted(persisted());
    value["source"].as_object_mut().unwrap().remove("agent");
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

/// Wall time may go backwards; monotonic bounds and schema checks still hold.
/// Recent order follows captured time (tested in journal::tests).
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
        ("/stored_width", json!(1001), "image_crop_dimensions"),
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

    // Non-window agent feeders cannot attach images.
    let mut value = submitted(paired());
    value["source"] = persisted()["source"].clone();
    assert_eq!(validate_submitted(&value), Err("agent_text_only"));

    // Reviewed capture mode and non-agent identity methods are rejected on the write path.
    value = submitted(paired());
    value["representations"][1]["capture_mode"] = json!("reviewed");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
    value = submitted(paired());
    value["source"]["identity_method"] = json!("editor_resource");
    assert_eq!(
        validate_submitted(&value),
        Err("invalid_submitted_metadata")
    );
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
fn agent_feeder_projects_an_honest_agent_source_without_native_fields() {
    let workspace = WorkspaceId::parse("agents").unwrap();
    let source = SourceId::parse("00000000-0000-4000-8000-000000000005").unwrap();
    let id = SubmissionId::parse("00000000-0000-4000-8000-00000000000b").unwrap();
    let text = "Dansk æøå\n日本語\n👩‍💻";
    let bytes = approved_text(text);
    let value = agent_text_metadata(
        &workspace,
        &source,
        Feeder::Note,
        &id,
        &bytes,
        &Item::default(),
        "2026-09-15T10:00:00.100Z",
        "2026-09-15T10:00:00.180Z",
        100_000_000,
        180_000_000,
    )
    .unwrap();
    assert_eq!(validate_submitted(&value), Ok(()));
    assert_eq!(value["adapter"]["submission_id"], id.as_str());
    assert_eq!(
        value["representations"][0]["approved_text_utf8_bytes"],
        text.len()
    );
    assert!(value.get("observation_id").is_none());
    assert!(value["authorization"].get("class").is_none());
    assert!(value["representations"][0].get("payload_id").is_none());
    assert_eq!(
        value["source"],
        json!({"source_id": source.as_str(), "kind": "agent",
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
    let mut image = paired();
    assert_eq!(validate_envelope(&image), Ok(()));
    image["source"] = value["source"].clone();
    assert_eq!(validate_envelope(&image), Err("invalid_envelope"));
    let mut git_image = paired();
    git_image["source"] = persisted()["source"].clone();
    assert_eq!(validate_envelope(&git_image), Err("agent_text_only"));
}

#[test]
fn non_agent_source_kinds_are_rejected_on_write_path() {
    for (kind, method, extra_key, extra_val) in [
        (
            "editor",
            "editor_resource",
            "editor",
            json!({"workspace_root_id": "fixture-root", "resource_scheme": "file"}),
        ),
        (
            "browser",
            "browser_sender_document",
            "browser",
            json!({"profile_id": "p", "tab_id": 1, "document_id": "d", "origin": "https://example.invalid", "private_mode": false}),
        ),
        (
            "native",
            "native_process_window",
            "source_token",
            json!("window-1"),
        ),
    ] {
        let mut value = submitted(persisted());
        let source = value["source"].as_object_mut().unwrap();
        source.remove("agent");
        source.insert("kind".into(), json!(kind));
        source.insert("identity_method".into(), json!(method));
        source.insert(extra_key.into(), extra_val);
        assert_eq!(
            validate_submitted(&value),
            Err("invalid_submitted_metadata"),
            "{kind}"
        );
    }
}

#[test]
fn app_owned_parsed_text_strings_are_zeroized() {
    let mut value = json!({"sensitive-key": [{"text": "synthetic private text"}]});
    zeroize_json(&mut value);
    assert_eq!(value, json!({}));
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

fn paired_note_image() -> Value {
    let mut value = paired();
    value["adapter"]["name"] = json!("note-image");
    value["source"]["agent"]["feeder"] = json!("note");
    value["authorization"]["grant_ids"] = json!(["agents-note-text"]);
    value["trigger"] = json!("manual");
    let img = &mut value["representations"][1];
    img["projection_version"] = json!("appshot-png/1");
    img["quality"] = json!({
        "status": "complete_for_extent",
        "reasons": [],
        "redacted_regions": 0,
        "limits_reached": []
    });
    img["extent"] = json!("user_image");
    img["capture_mode"] = json!("user_provided");
    img["crop_in_source_pixels"] = json!({
        "x": 0,
        "y": 0,
        "width": 1280,
        "height": 800
    });
    img["opaque_masks_in_stored_pixels"] = json!([]);
    img["source_scale"] = json!({
        "reference_space": "image_pixels",
        "pixels_per_unit_x": 1.0,
        "pixels_per_unit_y": 1.0
    });
    value
}

#[test]
fn note_user_image_envelope_and_cross_pairing_rules() {
    let valid = paired_note_image();
    assert_eq!(validate_envelope(&valid), Ok(()));
    assert_eq!(validate_submitted(&submitted(valid.clone())), Ok(()));

    // Image-only note without a paired text representation is rejected.
    let mut image_only_note = valid.clone();
    image_only_note["representations"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    image_only_note["modality_status"]["text"] = json!("not_enabled");
    image_only_note["temporal_relation"] = json!("single_modality");
    image_only_note["capture_group_id"] = Value::Null;
    assert_eq!(validate_envelope(&image_only_note), Err("invalid_envelope"));
    assert_eq!(
        validate_submitted(&submitted(image_only_note)),
        Err("invalid_submitted_metadata")
    );

    // Cross-pairing: window feeder must reject any note-only image variant.
    let mut win_with_all_note = paired();
    win_with_all_note["representations"][1]["capture_mode"] = json!("user_provided");
    win_with_all_note["representations"][1]["extent"] = json!("user_image");
    win_with_all_note["representations"][1]["source_scale"]["reference_space"] =
        json!("image_pixels");
    assert_eq!(
        validate_envelope(&win_with_all_note),
        Err("invalid_envelope")
    );
    assert_eq!(
        validate_submitted(&submitted(win_with_all_note)),
        Err("invalid_submitted_metadata")
    );
    for (pointer, bad) in [
        ("/representations/1/capture_mode", json!("user_provided")),
        ("/representations/1/extent", json!("user_image")),
        (
            "/representations/1/source_scale/reference_space",
            json!("image_pixels"),
        ),
    ] {
        let mut crossed = paired();
        *crossed.pointer_mut(pointer).unwrap() = bad;
        assert_eq!(
            validate_envelope(&crossed),
            Err("invalid_envelope"),
            "window {pointer}"
        );
        assert_eq!(
            validate_submitted(&submitted(crossed)),
            Err("invalid_submitted_metadata"),
            "window submitted {pointer}"
        );
    }

    // Cross-pairing: note feeder must reject any window-capture variant or bogus mode.
    for (pointer, bad) in [
        ("/representations/1/capture_mode", json!("automatic_native")),
        ("/representations/1/capture_mode", json!("window_capture")),
        ("/representations/1/extent", json!("window_surface")),
        (
            "/representations/1/source_scale/reference_space",
            json!("window_points"),
        ),
    ] {
        let mut crossed = valid.clone();
        *crossed.pointer_mut(pointer).unwrap() = bad;
        assert_eq!(
            validate_envelope(&crossed),
            Err("invalid_envelope"),
            "note {pointer}"
        );
        assert_eq!(
            validate_submitted(&submitted(crossed)),
            Err("invalid_submitted_metadata"),
            "note submitted {pointer}"
        );
    }

    // Text-only feeders cannot attach images regardless of envelope variant.
    for feeder in ["git", "shell", "transcript", "codex", "cursor"] {
        for base in [paired(), valid.clone()] {
            let mut wrong = base;
            wrong["source"]["agent"]["feeder"] = json!(feeder);
            assert_eq!(
                validate_envelope(&wrong),
                Err("agent_text_only"),
                "{feeder}"
            );
            assert_eq!(
                validate_submitted(&submitted(wrong)),
                Err("agent_text_only"),
                "{feeder} submitted"
            );
        }
    }
}
