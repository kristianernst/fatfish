//! Format 6 (`compact`, denormalized columns, `image/webp` + `dhash`, `WITHOUT ROWID` `vec_i8`,
//! and `sessions`/`session_links`/`session_frames` FK cascades).
use super::*;
use compact::Columns;

const NOW: &str = "2026-09-11T08:15:00.000000000Z";
const EXPIRY: &str = "2099-01-01T00:00:00.000000000Z";

fn example(name: &str) -> Value {
    serde_json::from_str(match name {
        "text" => include_str!("../../../tests/fixtures/journal/observation-text.json"),
        "paired" => include_str!("../../../tests/fixtures/journal/observation-paired.json"),
        _ => include_str!("../../../tests/fixtures/journal/observation-image.json"),
    })
    .unwrap()
}

/// The columns a writer derives from `envelope`, with wall times canonical as it stores them.
fn columns(envelope: &Value) -> (Vec<String>, [i64; 6]) {
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    let n = |v: &Value| s(v).parse::<i64>().unwrap();
    let (auth, time) = (&envelope["authorization"], &envelope["time"]);
    let texts = vec![
        s(&envelope["observation_id"]),
        s(&envelope["workspace_id"]),
        s(&envelope["source"]["source_id"]),
        s(&envelope["device_id"]),
        s(&envelope["boot_id"]),
        s(&envelope["adapter"]["submission_id"]),
        canonical(&s(&time["wall_start"])).unwrap(),
        canonical(&s(&time["wall_end"])).unwrap(),
        s(&time["clock_domain_id"]),
    ];
    let numbers = [
        n(&envelope["device_sequence"]),
        n(&auth["policy_epoch"]),
        n(&auth["source_epoch"]),
        n(&auth["session_epoch"]),
        n(&time["monotonic_start_ns"]),
        n(&time["monotonic_end_ns"]),
    ];
    (texts, numbers)
}

fn view<'a>((t, n): &'a (Vec<String>, [i64; 6])) -> Columns<'a> {
    Columns {
        observation_id: &t[0],
        workspace_id: &t[1],
        source_id: &t[2],
        device_id: &t[3],
        device_sequence: n[0],
        boot_id: &t[4],
        adapter_submission_id: &t[5],
        policy_epoch: n[1],
        source_epoch: n[2],
        session_epoch: n[3],
        wall_start_utc: &t[6],
        wall_end_utc: &t[7],
        monotonic_start_ns: n[4],
        monotonic_end_ns: n[5],
        clock_domain_id: &t[8],
    }
}

/// Every row of `table` as a read rebuilds it: (rowid, whole envelope), by rowid.
fn rebuilt(db: &Connection, table: &str) -> Vec<(i64, Value)> {
    let sql = format!(
        "SELECT o.rowid,{} FROM {table} o ORDER BY o.rowid",
        compact::stored!()
    );
    let rows = db.query(&sql, &[]).unwrap();
    rows.iter()
        .map(|row| {
            let env = compact::parse_envelope(&row[1..]).unwrap();
            let id = compact::row_observation_id(&row[1..]).unwrap();
            assert_eq!(env.0["observation_id"].as_str(), Some(id.as_str()));
            let mut owned_row = row[1..].to_vec();
            let (owned_id, _, _, owned_env) = compact::parse_row_owned(&mut owned_row).unwrap();
            assert_eq!(owned_id, id);
            assert_eq!(owned_env.0, env.0);
            (integer(row[0].clone()).unwrap(), env.0.clone())
        })
        .collect()
}

/// Stores `envelope` the way the writer does and reads it back the way a read does.
fn round_trip(db: &Connection, envelope: &Value, row: &(Vec<String>, [i64; 6])) -> (Value, Value) {
    db.execute("DELETE FROM temp.o", &[]).unwrap();
    let mut stored = envelope.clone();
    compact::compact(&mut stored, &view(row));
    compact::insert(db, "temp.o", &view(row), &stored.to_string(), EXPIRY).unwrap();
    let mut read = rebuilt(db, "temp.o");
    (stored, read.remove(0).1)
}

#[test]
fn every_envelope_reads_back_exactly_as_written() {
    let f = Fixture::new();
    let j = f.create();
    j.db.execute(
        "CREATE TEMP TABLE o AS SELECT * FROM observations WHERE 0",
        &[],
    )
    .unwrap();
    let canonical_times = |mut v: Value| {
        v["time"]["wall_start"] = json!(NOW);
        v["time"]["wall_end"] = json!(NOW);
        let time = v["time"].clone();
        for rep in v["representations"].as_array_mut().unwrap() {
            rep["time"] = time.clone();
        }
        v
    };
    let mut skewed = canonical_times(example("text"));
    skewed["device_sequence"] = json!("0042");
    let cases = [
        ("text", example("text")),
        ("paired", example("paired")),
        ("image", example("image")),
        ("text, canonical times", canonical_times(example("text"))),
        ("paired, equal times", canonical_times(example("paired"))),
        ("text, a field unlike its column", skewed),
    ];
    for (name, envelope) in cases {
        let row = columns(&envelope);
        let (stored, read) = round_trip(&j.db, &envelope, &row);
        assert_eq!(read, envelope, "{name}");
        assert!(stored.get("observation_id").is_none(), "{name}");
        assert!(stored["authorization"].get("class").is_none(), "{name}");
        let reps = |v: &Value| v["representations"].as_array().unwrap().len();
        assert_eq!(reps(&read), reps(&envelope), "{name}");
    }
    let row = columns(&canonical_times(example("text")));
    let (stored, _) = round_trip(&j.db, &canonical_times(example("text")), &row);
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][0].get("time").is_none());
    let paired = canonical_times(example("paired"));
    let (stored, _) = round_trip(&j.db, &paired, &columns(&paired));
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][1].get("time").is_some());
    let (stored, _) = round_trip(&j.db, &example("text"), &columns(&example("text")));
    assert!(
        stored.get("time").is_some(),
        "milliseconds are not the stored form"
    );
}

#[test]
fn the_writer_stores_the_compact_form_and_reads_return_the_whole_envelope() {
    let f = Fixture::new();
    let mut j = f.create();
    for paired in [false, true] {
        let s = submitted(&j, CANARY, "personal", NOW, paired);
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        let raw =
            j.db.scalar(
                "SELECT envelope_json FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap();
        let raw: Value = serde_json::from_str(text(&raw).unwrap()).unwrap();
        let record = j.item(&workspace(), &id).unwrap().unwrap();
        assert!(raw.get("observation_id").is_none());
        assert!(raw.get("time").is_none());
        assert_eq!(record.envelope["observation_id"], id.as_str());
        assert_eq!(record.envelope["authorization"]["class"], "capture");
        assert_eq!(schema::validate_envelope(&record.envelope), Ok(()));
        let mut again = record.envelope.clone();
        compact::compact(&mut again, &view(&columns(&record.envelope)));
        assert_eq!(again, raw, "paired={paired}");
    }
}

#[test]
fn format_6_supports_webp_dhash_and_sessions_cascade() {
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", NOW, true);
    register(&mut j, &s);
    // Replace image payload with image/webp + 128-byte tiled dHash using a matching keyed digest.
    let webp = crate::appshot::webp::synthetic_webp_vp8l(1, 1);
    let webp_len = webp.len();
    let proj = s
        .payloads
        .iter()
        .find(|p| p.modality == Modality::Image)
        .unwrap()
        .projection_version
        .clone();
    let mut webp_payload =
        j.prepare_payload(&s.workspace, Modality::Image, "image/webp", &proj, webp);
    webp_payload.dhash = Some(vec![0x5Au8; 128]);
    let img_idx = s
        .payloads
        .iter()
        .position(|p| p.modality == Modality::Image)
        .unwrap();
    s.payloads[img_idx] = webp_payload;
    let reps = s.metadata["representations"].as_array_mut().unwrap();
    let img_rep = reps.iter_mut().find(|r| r["kind"] == "image").unwrap();
    img_rep["mime_type"] = json!("image/webp");
    img_rep["encoded_bytes"] = json!(webp_len);
    img_rep["stored_width"] = json!(1);
    img_rep["stored_height"] = json!(1);
    img_rep["crop_in_source_pixels"] = json!({"x": 0, "y": 0, "width": 1, "height": 1});
    img_rep["opaque_masks_in_stored_pixels"] = json!([]);
    let (obs_id, _) = commit(&mut j, s);

    // Verify stored WebP encoding and 128 B dhash.
    let rows =
        j.db.query(
            "SELECT encoding, length(dhash) FROM payloads WHERE modality='image'",
            &[],
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], Cell::Text("image/webp".into()));
    assert_eq!(rows[0][1], Cell::Integer(128));

    // Verify invalid dhash length (e.g. 16 bytes) drops the bad image modality at intake.
    let mut bad = submitted(&j, CANARY, "personal", NOW, true);
    bad.payloads
        .iter_mut()
        .find(|p| p.modality == Modality::Image)
        .unwrap()
        .dhash = Some(vec![0u8; 16]);
    let (bad_id, _) = commit(&mut j, bad);
    let bad_rec = j.item(&workspace(), &bad_id).unwrap().unwrap();
    assert_eq!(bad_rec.envelope["modality_status"]["image"], "failed");
    assert_eq!(
        j.db.scalar("SELECT count(*) FROM payloads WHERE modality='image'", &[])
            .unwrap(),
        Cell::Integer(1)
    );

    // Verify sessions + session_links + session_frames FK cascade behavior on forget.
    j.db.execute(
        "INSERT INTO sessions VALUES('sess-1','personal','auth-fix','committed','walkthrough',?2,?1,?1,?1)",
        &[Param::Text(NOW), Param::Text(&obs_id)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_links VALUES('sess-1',?1,NULL,'produced','brief',?2)",
        &[Param::Text(&obs_id), Param::Text(NOW)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_links VALUES('sess-1',NULL,'repo:fatfish','anchor','repo:fatfish',?1)",
        &[Param::Text(NOW)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_frames VALUES('frame-1','sess-1',?1,1,1,1,1,'pinned','cap',X'89504e47',?2)",
        &[Param::Text(&obs_id), Param::Text(NOW)],
    )
    .unwrap();
    j.forget(&Forget::Item {
        workspace: workspace(),
        observation_id: obs_id,
    })
    .unwrap();
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM sessions WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on sessions.brief_item_id"
    );
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM session_links WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on session_links"
    );
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM session_frames WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on session_frames"
    );
}

#[test]
fn legacy_non_agent_rows_remain_readable_in_existing_journals() {
    let f = Fixture::new();
    let mut j = f.create();
    for (name, kind) in [("text", "browser"), ("paired", "native")] {
        let mut envelope = example(name);
        envelope["workspace_id"] = json!("personal");
        let obs_id = envelope["observation_id"].as_str().unwrap().to_owned();
        let src = envelope["source"].clone();
        let src_id = SourceId::parse(src["source_id"].as_str().unwrap()).unwrap();
        j.register_source(&workspace(), &src_id, &src).unwrap();
        let row = columns(&envelope);
        let mut stored = envelope.clone();
        compact::compact(&mut stored, &view(&row));
        compact::insert(
            &j.db,
            "observations",
            &view(&row),
            &stored.to_string(),
            EXPIRY,
        )
        .unwrap();

        let rec = j.item(&workspace(), &obs_id).unwrap().unwrap();
        assert_eq!(rec.envelope["source"]["kind"], kind);
        assert_eq!(rec.envelope, envelope);
    }
    let recent = j.recent(&workspace(), &Filter::default(), 10).unwrap();
    assert_eq!(recent.len(), 2);
}

#[test]
fn pinned_note_user_image_commits_with_30d_retention_and_reads_cleanly() {
    use std::rc::Rc;

    use crate::clock::ManualClock;

    let start_ns = u64::try_from(schema::wall_ns(NOW).unwrap()).unwrap();
    let clock = Rc::new(ManualClock::new(start_ns));
    let f = Fixture::new();
    let mut j =
        Journal::open_at(&f.directory, f.key.as_ref(), true, Box::new(clock.clone())).unwrap();

    let ws = WorkspaceId::parse("agents").unwrap();
    let note_src = SourceId::parse("fa7f1500-0000-4000-8000-000000000002").unwrap();
    let win_src = SourceId::parse("fa7f1500-0000-4000-8000-000000000003").unwrap();
    let note_approved = json!({
        "source_id": note_src.as_str(),
        "kind": "agent",
        "identity_method": "agent_feeder",
        "agent": {"feeder": "note"},
        "approved_label": null,
        "approved_locator": null,
    });
    let win_approved = json!({
        "source_id": win_src.as_str(),
        "kind": "agent",
        "identity_method": "agent_feeder",
        "agent": {"feeder": "window"},
        "approved_label": null,
        "approved_locator": null,
    });
    j.register_source(&ws, &note_src, &note_approved).unwrap();
    j.register_source(&ws, &win_src, &win_approved).unwrap();

    let rgba = [40u8, 120, 200, 255].repeat(16 * 12);
    let png = crate::appshot::encode_stripped_png(&rgba, 16, 12).unwrap();
    let dhash = crate::appshot::TiledDhash::from_rgba(&rgba, 16, 12)
        .unwrap()
        .to_bytes();

    let make_submission = |j: &Journal,
                           src: &SourceId,
                           approved: &Value,
                           feeder: &str,
                           text_str: &str,
                           capture_mode: &str,
                           extent: &str,
                           reference_space: &str,
                           pinned: bool| {
        let sub_id = SubmissionId::parse(&random_id().unwrap()).unwrap();
        let group_id = random_id().unwrap();
        let text_bytes = approved_text(text_str);
        let text_payload = j.prepare_payload(
            &ws,
            Modality::Text,
            TEXT_ENCODING,
            TEXT_PROJECTION,
            text_bytes,
        );
        let mut img_payload = j.prepare_payload(
            &ws,
            Modality::Image,
            "image/png",
            crate::appshot::APPSHOT_PNG_PROJECTION,
            png.clone(),
        );
        img_payload.dhash = Some(dhash.to_vec());
        let captured = json!({
            "wall_start": NOW,
            "wall_end": NOW,
            "monotonic_start_ns": "1000",
            "monotonic_end_ns": "1001",
            "clock_domain_id": SYNTHETIC_BOOT,
        });
        let metadata = json!({
            "schema_version": 1,
            "device_id": SYNTHETIC_DEVICE,
            "boot_id": SYNTHETIC_BOOT,
            "workspace_id": ws.as_str(),
            "adapter": {
                "name": "note-image",
                "version": env!("CARGO_PKG_VERSION"),
                "submission_id": sub_id.as_str(),
            },
            "source": approved,
            "authorization": {
                "policy_version": 1,
                "policy_epoch": "0",
                "session_epoch": "0",
                "source_epoch": "0",
                "grant_ids": [format!("agents-{feeder}-text")],
            },
            "time": captured,
            "trigger": "manual",
            "actor": "unknown",
            "capture_group_id": group_id,
            "temporal_relation": "time_adjacent",
            "representations": [
                {
                    "time": captured,
                    "projection_version": TEXT_PROJECTION,
                    "quality": {
                        "status": "complete_for_extent",
                        "reasons": [],
                        "redacted_regions": 0,
                        "limits_reached": [],
                    },
                    "kind": "text",
                    "extent": "explicit_document",
                    "approved_text_utf8_bytes": text_str.len(),
                    "editable_state": "unknown",
                },
                {
                    "time": captured,
                    "projection_version": crate::appshot::APPSHOT_PNG_PROJECTION,
                    "quality": {
                        "status": "complete_for_extent",
                        "reasons": [],
                        "redacted_regions": 0,
                        "limits_reached": [],
                    },
                    "kind": "image",
                    "extent": extent,
                    "mime_type": "image/png",
                    "capture_mode": capture_mode,
                    "review": null,
                    "original_width": 16,
                    "original_height": 12,
                    "stored_width": 16,
                    "stored_height": 12,
                    "encoded_bytes": png.len(),
                    "color_space": "sRGB",
                    "crop_in_source_pixels": {"x": 0, "y": 0, "width": 16, "height": 12},
                    "opaque_masks_in_stored_pixels": [],
                    "source_scale": {
                        "reference_space": reference_space,
                        "pixels_per_unit_x": 1.0,
                        "pixels_per_unit_y": 1.0,
                    },
                }
            ],
            "modality_status": {"text": "available", "image": "available"},
        });
        JournalSubmission {
            id: sub_id,
            workspace: ws.clone(),
            source: src.clone(),
            device: DeviceId::parse(SYNTHETIC_DEVICE).unwrap(),
            boot: BootId::parse(SYNTHETIC_BOOT).unwrap(),
            wall_start_utc: NOW.into(),
            wall_end_utc: NOW.into(),
            monotonic_start_ns: 1000,
            monotonic_end_ns: 1001,
            retention: RetentionClass::Text,
            metadata,
            payloads: vec![text_payload, img_payload],
            appshot_meta: Some(AppshotMeta {
                tiled_dhash: Some(dhash),
                pinned,
            }),
        }
    };

    let note_sub = make_submission(
        &j,
        &note_src,
        &note_approved,
        "note",
        "Whiteboard architecture sketch for multimodal storage",
        "user_provided",
        "user_image",
        "image_pixels",
        true,
    );
    let win_sub = make_submission(
        &j,
        &win_src,
        &win_approved,
        "window",
        "Window screenshot pinned still expires in 7 days",
        "automatic_native",
        "window_surface",
        "window_points",
        true,
    );
    let (note_id, _) = commit(&mut j, note_sub);
    let (win_id, _) = commit(&mut j, win_sub);

    // Verify pinned=1 and 30-day image expiry on note vs 7-day image expiry on window.
    let expected_30d = expiry(NOW, TEXT_RETENTION_DAYS).unwrap();
    let expected_7d = expiry(NOW, IMAGE_RETENTION_DAYS).unwrap();
    assert_eq!(
        j.db.scalar(
            "SELECT pinned FROM appshot_meta WHERE observation_id=?1",
            &[Param::Text(&note_id)],
        )
        .unwrap(),
        Cell::Integer(1)
    );
    assert_eq!(
        j.db.scalar(
            "SELECT expires_at_utc FROM observation_payloads WHERE observation_id=?1 AND modality='image'",
            &[Param::Text(&note_id)],
        )
        .unwrap(),
        Cell::Text(expected_30d.clone())
    );
    assert_eq!(
        j.db.scalar(
            "SELECT expires_at_utc FROM observation_payloads WHERE observation_id=?1 AND modality='image'",
            &[Param::Text(&win_id)],
        )
        .unwrap(),
        Cell::Text(expected_7d)
    );

    // Verify all existing read paths (`item`, `recent`, `search_filtered`, `item_image`).
    let item = j.item(&ws, &note_id).unwrap().unwrap();
    assert_eq!(item.image_availability, "retained");
    assert_eq!(item.envelope["source"]["agent"]["feeder"], "note");
    assert_eq!(
        item.envelope["representations"][1]["capture_mode"],
        "user_provided"
    );
    assert_eq!(item.envelope["representations"][1]["extent"], "user_image");
    assert_eq!(
        item.envelope["representations"][1]["source_scale"]["reference_space"],
        "image_pixels"
    );
    assert_eq!(schema::validate_envelope(&item.envelope), Ok(()));

    let recent = j
        .recent(
            &ws,
            &Filter {
                feeders: vec![Feeder::Note],
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].envelope["observation_id"], note_id.as_str());
    assert_eq!(recent[0].image_availability, "retained");

    let searched = j
        .search_filtered(&ws, "whiteboard multimodal", &Filter::default(), 10)
        .unwrap();
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0].envelope["observation_id"], note_id.as_str());

    let stored_img = j.item_image(&ws, &note_id).unwrap().unwrap();
    assert_eq!(stored_img.encoding, "image/png");
    assert_eq!((stored_img.width, stored_img.height), (16, 12));
    assert_eq!(stored_img.bytes.as_slice(), png.as_slice());

    // Advance 10 days: window image expires at 7d, note image stays retained for 30d.
    let day_ns = 86_400_000_000_000u64;
    clock.advance(10 * day_ns);
    let now_10d = wall_utc(clock.wall_ns());
    j.expire(&now_10d).unwrap();
    assert!(j.item_image(&ws, &win_id).unwrap().is_none());
    assert!(j.item_image(&ws, &note_id).unwrap().is_some());
    assert_eq!(
        j.item(&ws, &note_id).unwrap().unwrap().image_availability,
        "retained"
    );

    // Advance past 30 days: note and its image expire cleanly together.
    clock.advance(21 * day_ns);
    let now_31d = wall_utc(clock.wall_ns());
    j.expire(&now_31d).unwrap();
    assert!(j.item(&ws, &note_id).unwrap().is_none());
    assert!(j.item_image(&ws, &note_id).unwrap().is_none());
}
