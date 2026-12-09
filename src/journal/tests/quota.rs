use super::*;

fn payload_bytes(submission: &JournalSubmission) -> u64 {
    submission
        .payloads
        .iter()
        .map(|p| p.bytes.len() as u64)
        .sum()
}

fn leave_metadata_room(journal: &mut Journal) {
    assert!(journal.checkpoint().unwrap());
    let padding = File::create(journal.directory.join("quota.padding")).unwrap();
    padding
        .set_len(
            STORE_QUOTA - directory_bytes(&journal.directory).unwrap() - 1024 * 1024 - 64 * 1024,
        )
        .unwrap();
    assert!(journal.payload_budget(0).unwrap());
}

#[test]
fn quota_preserves_later_observations_of_existing_payloads() {
    for paired in [false, true] {
        let fixture = Fixture::new();
        let mut journal = fixture.create();
        let marker = CANARY.repeat(4096);
        let date = now_utc();
        let first = submitted(&journal, &marker, "personal", &date, paired);
        register(&mut journal, &first);
        let (first_id, first_sequence) = commit(&mut journal, first);
        let later = (OffsetDateTime::now_utc() + Duration::seconds(1))
            .format(&Rfc3339)
            .unwrap();
        let repeat = submitted(&journal, &marker, "personal", &later, paired);
        leave_metadata_room(&mut journal);
        assert!(!journal.payload_budget(payload_bytes(&repeat)).unwrap());

        let (later_id, later_sequence) = commit(&mut journal, repeat);
        assert_ne!(first_id, later_id);
        assert_eq!(later_sequence, first_sequence + 1);
        assert_eq!(count(&journal, "observations"), 2);
        assert_eq!(count(&journal, "payloads"), if paired { 2 } else { 1 });
        assert_eq!(
            count(&journal, "observation_payloads"),
            if paired { 4 } else { 2 }
        );
        assert_eq!(count(&journal, "text_search"), 1);
        let rows = journal.timeline(&workspace(), 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.text.is_some()));
        if paired {
            assert!(rows.iter().all(|row| row.image_availability == "retained"));
        }
    }
}

#[test]
fn quota_still_charges_changed_content_projection_and_workspace() {
    for changed in ["content", "projection", "workspace"] {
        let fixture = Fixture::new();
        let mut journal = fixture.create();
        let marker = CANARY.repeat(4096);
        let date = now_utc();
        let first = submitted(&journal, &marker, "personal", &date, false);
        register(&mut journal, &first);
        commit(&mut journal, first);
        let content = if changed == "content" {
            format!("{marker}changed")
        } else {
            marker
        };
        let scope = if changed == "workspace" {
            "other"
        } else {
            "personal"
        };
        let mut next = submitted(&journal, &content, scope, &date, false);
        if changed == "workspace" {
            next.source = SourceId::parse(&random_id().unwrap()).unwrap();
            next.metadata["source"]["source_id"] = json!(next.source.as_str());
            register(&mut journal, &next);
        } else if changed == "projection" {
            next.payloads[0].projection_version = "native-ax/2".into();
            next.payloads[0].keyed_digest = journal.digest(&next.workspace, &next.payloads[0]);
            next.metadata["representations"][0]["projection_version"] = json!("native-ax/2");
        }
        leave_metadata_room(&mut journal);
        assert_eq!(journal.store(next), Outcome::WriteFailed);
        assert_eq!(count(&journal, "observations"), 1);
        assert_eq!(count(&journal, "payloads"), 1);
        assert_eq!(count(&journal, "text_search"), 1);
        assert_eq!(
            journal
                .db
                .scalar("SELECT next_device_sequence FROM control_state", &[])
                .unwrap(),
            Cell::Integer(2)
        );
    }
}

#[test]
fn quota_suppresses_new_image_while_reusing_text() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let marker = CANARY.repeat(4096);
    let date = now_utc();
    let mut first = submitted(&journal, &marker, "personal", &date, true);
    first.payloads.pop();
    first.metadata["representations"]
        .as_array_mut()
        .unwrap()
        .pop();
    first.metadata["modality_status"]["image"] = json!("not_enabled");
    first.metadata["temporal_relation"] = json!("single_modality");
    first.metadata["capture_group_id"] = Value::Null;
    register(&mut journal, &first);
    commit(&mut journal, first);
    let paired = submitted(&journal, &marker, "personal", &date, true);
    leave_metadata_room(&mut journal);
    assert!(
        !journal
            .payload_budget(paired.payloads[1].bytes.len() as u64)
            .unwrap()
    );

    let (id, sequence) = commit(&mut journal, paired);
    assert_eq!(sequence, 2);
    assert_eq!(count(&journal, "payloads"), 1);
    let rows = journal.timeline(&workspace(), 10).unwrap();
    let row = rows
        .iter()
        .find(|row| row.envelope["observation_id"] == id)
        .unwrap();
    assert_eq!(row.envelope["modality_status"]["image"], "suppressed");
    assert!(row.text.is_some());
}

#[test]
fn quota_suppresses_expired_image_before_reusing_live_text() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let date = now_utc();
    let first = submitted(&journal, CANARY, "personal", &date, true);
    register(&mut journal, &first);
    commit(&mut journal, first);
    journal
        .db
        .execute(
            "UPDATE observation_payloads SET expires_at_utc='2000-01-01T00:00:00.000000000Z' WHERE modality='image'",
            &[],
        )
        .unwrap();
    leave_metadata_room(&mut journal);
    let repeat = submitted(&journal, CANARY, "personal", &date, true);
    assert!(!journal.payload_budget(payload_bytes(&repeat)).unwrap());
    let (id, sequence) = commit(&mut journal, repeat);
    assert_eq!(sequence, 2);
    assert_eq!(count(&journal, "payloads"), 1);
    assert_eq!(count(&journal, "text_search"), 1);
    let rows = journal.timeline(&workspace(), 10).unwrap();
    let row = rows
        .iter()
        .find(|row| row.envelope["observation_id"] == id)
        .unwrap();
    assert_eq!(row.envelope["modality_status"]["image"], "suppressed");
    assert!(row.text.is_some());
}

#[test]
fn quota_rechecks_payload_reuse_after_expiry() {
    for explicit_expire in [false, true] {
        let fixture = Fixture::new();
        let mut journal = fixture.create();
        let marker = CANARY.repeat(4096);
        let date = now_utc();
        let first = submitted(&journal, &marker, "personal", &date, true);
        register(&mut journal, &first);
        commit(&mut journal, first);
        leave_metadata_room(&mut journal);
        journal
            .db
            .execute(
                "UPDATE observation_payloads SET expires_at_utc='2000-01-01T00:00:00.000000000Z'",
                &[],
            )
            .unwrap();
        if explicit_expire {
            journal.expire(&date).unwrap();
        }
        let repeat = submitted(&journal, &marker, "personal", &date, true);
        assert_eq!(journal.store(repeat), Outcome::WriteFailed);
        assert_eq!(count(&journal, "payloads"), 0);
        assert_eq!(count(&journal, "text_search"), 0);
        assert_eq!(count(&journal, "observations"), 1);
    }
}

#[test]
fn forget_reclaims_main_database_pages_for_quota() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let marker = CANARY.repeat(8000);
    let mut registered = false;
    for index in 0..5 {
        let submission = submitted(
            &journal,
            &format!("{marker}{index}"),
            "personal",
            DATE,
            false,
        );
        if !registered {
            register(&mut journal, &submission);
            registered = true;
        }
        commit(&mut journal, submission);
    }
    assert!(journal.checkpoint().unwrap());
    let before = fs::metadata(fixture.directory.join("journal.db"))
        .unwrap()
        .len();
    leave_metadata_room(&mut journal);
    let next = submitted(&journal, &format!("{marker}next"), "personal", DATE, false);
    let incoming = next.payloads[0].bytes.len() as u64;
    assert!(!journal.payload_budget(incoming).unwrap());
    assert_eq!(journal.forget(&Forget::All).unwrap(), 5);
    assert!(journal.checkpoint().unwrap());
    let after = fs::metadata(fixture.directory.join("journal.db"))
        .unwrap()
        .len();
    assert!(
        after + 64 * 1024 < before,
        "main db did not shrink: before={before} after={after}"
    );
    assert!(journal.payload_budget(incoming).unwrap());
    commit(&mut journal, next);
    assert_eq!(count(&journal, "payloads"), 1);
}

#[test]
fn text_quota_pressure_checkpoints_wal_below_ceiling() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let first = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &first);
    commit(&mut journal, first);
    assert!(journal.checkpoint().unwrap());
    journal
        .db
        .execute("CREATE TABLE wal_pressure(data BLOB)", &[])
        .unwrap();
    journal
        .db
        .execute("INSERT INTO wal_pressure VALUES(zeroblob(1))", &[])
        .unwrap();
    let mut blob = vec![0x5A; 256 * 1024];
    let wal = fixture.directory.join("journal.db-wal");
    for round in 0..16u8 {
        blob.fill(round);
        journal
            .db
            .execute("UPDATE wal_pressure SET data=?1", &[Param::Blob(&blob)])
            .unwrap();
        if fs::metadata(&wal).map(|m| m.len()).unwrap_or(0) >= 2 * 1024 * 1024 {
            break;
        }
    }
    let wal_len = fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
    assert!(wal_len < wal_ceiling());
    assert!(
        wal_len >= 2 * 1024 * 1024,
        "reclaimable WAL stayed at {wal_len}"
    );
    let submission = submitted(&journal, &CANARY.repeat(4096), "personal", DATE, false);
    let incoming = submission.payloads[0].bytes.len() as u64;
    let allowance = incoming * 4 + 1024 * 1024;
    let padding = File::create(fixture.directory.join("quota.padding")).unwrap();
    padding
        .set_len(
            STORE_QUOTA - directory_bytes(&fixture.directory).unwrap() - allowance + 1024 * 1024,
        )
        .unwrap();
    assert!(!journal.payload_budget(incoming).unwrap());
    assert!(matches!(
        journal.store(submission),
        Outcome::Committed { .. }
    ));
    assert_eq!(count(&journal, "payloads"), 2);
}

#[test]
fn external_reader_cannot_force_capture_past_the_wal_ceiling() {
    assert_eq!(WAL_CEILING, 64 * 1024 * 1024);
    let _cap = TestCap::wal(2 * 1024 * 1024);
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute("CREATE TABLE wal_pressure(data BLOB)", &[])
        .unwrap();
    j.checkpoint().unwrap();
    let reader = f
        .cipher
        .open(&f.directory.join("journal.db"), f.key.as_ref(), true)
        .unwrap();
    reader.execute("BEGIN", &[]).unwrap();
    reader
        .query("SELECT observation_id FROM observations", &[])
        .unwrap();
    let bytes = vec![0u8; 256 * 1024];
    let wal = f.directory.join("journal.db-wal");
    while fs::metadata(&wal).unwrap().len() < wal_ceiling() - 512 * 1024 {
        j.db.execute(
            "INSERT INTO wal_pressure VALUES(?1)",
            &[Param::Blob(&bytes)],
        )
        .unwrap();
    }
    let before = fs::metadata(&wal).unwrap().len();
    assert!(before < wal_ceiling());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(j.store(s), Outcome::WriteFailed);
    assert_eq!(fs::metadata(&wal).unwrap().len(), before);
    assert_eq!(count(&j, "observations"), 1);
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    commit(&mut j, s);
    assert!(fs::metadata(&wal).unwrap().len() < wal_ceiling());
    assert_eq!(count(&j, "observations"), 2);
}
#[test]
fn quota_pressure_suppresses_optional_image_before_permitted_text() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, true);
    register(&mut j, &s);
    j.checkpoint().unwrap();
    let text_bytes = s.payloads[0].bytes.len() as u64;
    let budget = 1024 * 1024 + text_bytes * 4 + 1024;
    let padding = File::create(f.directory.join("quota.padding")).unwrap();
    padding
        .set_len(STORE_QUOTA - directory_bytes(&f.directory).unwrap() - budget)
        .unwrap();
    commit(&mut j, s);
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert!(rows[0].envelope["modality_status"]["image"] == "suppressed");
    assert!(rows[0].text.is_some());
    assert_eq!(image_payload_count(&j), 0);
}
#[test]
fn quota_pressure_reclaims_expiry_and_wal_before_suppressing_images() {
    for expired in [false, true] {
        let f = Fixture::new();
        let mut j = f.create();
        let old = submitted(&j, "old-synthetic-text", "personal", DATE, false);
        register(&mut j, &old);
        commit(&mut j, old);
        let s = submitted(&j, CANARY, "personal", DATE, true);
        register(&mut j, &s);
        j.checkpoint().unwrap();
        if expired {
            j.db.execute(
                "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
                &[],
            )
            .unwrap();
        }
        // Repeated updates leave reclaimable WAL without growing the main database.
        for _ in 0..32 {
            j.db.execute(
                "UPDATE journal_maintenance SET cleanup_pending=1-cleanup_pending WHERE singleton=1",
                &[],
            ).unwrap();
        }
        let budget = 1024 * 1024 + s.payloads[0].bytes.len() as u64 * 4 + 1024;
        let padding = File::create(f.directory.join("quota.padding")).unwrap();
        padding
            .set_len(STORE_QUOTA - directory_bytes(&f.directory).unwrap() - budget)
            .unwrap();
        assert!(!j.payload_budget(payload_bytes(&s)).unwrap());
        assert!(matches!(j.store(s), Outcome::Committed { .. }));
        assert_eq!(count(&j, "payloads"), if expired { 2 } else { 3 });
        let rows = j.timeline(&workspace(), 10).unwrap();
        assert!(rows[0].text.is_some());
        assert_eq!(rows[0].image_availability, "retained");
    }
}

fn tiny_2x2_png(rgb: [u8; 3]) -> Vec<u8> {
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, 2, 2);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels = [
        rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1],
        rgb[2],
    ];
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    encoded
}

#[test]
fn image_ring_eviction_pages_past_1000_live_images() {
    let f = Fixture::new();
    let views = crate::storage::host::TempDir(
        f.directory
            .parent()
            .unwrap()
            .join(format!("fatfish-ring-views-{}", random_id().unwrap())),
    );
    fs::create_dir_all(&views.0).unwrap();

    let mut j = f.create_with_views(views.0.clone());
    j.set_image_ring_cap(u64::MAX);

    let pinned_png = tiny_2x2_png([10, 20, 30]);
    let victim_png = tiny_2x2_png([200, 100, 50]);

    let seed_first = submitted(&j, "ringnote0", "personal", DATE, true);
    register(&mut j, &seed_first);
    drop(seed_first);

    j.begin_batch(16 * 1024 * 1024).unwrap();
    let mut ids = Vec::with_capacity(1001);
    for i in 0..1001usize {
        // Same timestamp for every item so keyset paging exercises (wall_start_utc, device_sequence, observation_id).
        let mut s = submitted(&j, &format!("ringnote{i}"), "personal", DATE, true);
        let img = if i == 1000 { &victim_png } else { &pinned_png };
        s.payloads[1].bytes = Zeroizing::new(img.clone());
        s.payloads[1].keyed_digest = j.digest(&s.workspace, &s.payloads[1]);
        let rep = &mut s.metadata["representations"][1];
        rep["encoded_bytes"] = json!(img.len());
        rep["original_width"] = json!(2);
        rep["original_height"] = json!(2);
        rep["stored_width"] = json!(2);
        rep["stored_height"] = json!(2);
        rep["crop_in_source_pixels"] = json!({"x": 0, "y": 0, "width": 2, "height": 2});
        rep["opaque_masks_in_stored_pixels"] = json!([{"x": 0, "y": 0, "width": 1, "height": 1}]);
        if i < 1000 {
            s.appshot_meta = Some(AppshotMeta {
                tiled_dhash: None,
                pinned: true,
            });
        }
        let (obs_id, _) = commit(&mut j, s);
        ids.push(obs_id);
    }
    j.commit_batch().unwrap();

    let victim_id = &ids[1000];
    let pinned_id = &ids[0];
    fs::write(views.0.join(format!("{victim_id}.png")), b"victim").unwrap();
    fs::write(views.0.join(format!("{pinned_id}.png")), b"pinned").unwrap();

    // The 1001st observation sits on page 2 of RING_ROWS_SQL and is the only unpinned image.
    let evicted = j.evict_image_ring(0).unwrap();
    assert_eq!(evicted, vec![victim_id.clone()]);
    assert!(!views.0.join(format!("{victim_id}.png")).exists());
    assert!(views.0.join(format!("{pinned_id}.png")).exists());

    // Orphaned image payload is removed while the observation and its text survive.
    let live_image_payloads = integer(
        j.db.scalar("SELECT count(*) FROM payloads WHERE modality='image'", &[])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(live_image_payloads, 1);
    assert_eq!(count(&j, "observations"), 1001);
    let victim_rec = j.item(&workspace(), victim_id).unwrap().unwrap();
    assert_eq!(victim_rec.image_availability, "expired");
    assert_eq!(victim_rec.text_availability, "retained");
}

#[test]
fn ring_size_sql_excludes_pinned_and_shared_pinned_payloads() {
    use super::super::evict::RING_SIZE_SQL;

    let f = Fixture::new();
    let mut j = f.create();
    j.set_image_ring_cap(u64::MAX);

    let pinned_only_png = tiny_2x2_png([1, 2, 3]);
    let shared_png = tiny_2x2_png([4, 5, 6]);
    let unpinned_png = tiny_2x2_png([7, 8, 9]);

    let make_img =
        |j: &Journal, label: &str, when: &str, bytes: &[u8], pinned: bool| -> JournalSubmission {
            let mut s = submitted(j, label, "personal", when, true);
            s.payloads[1].bytes = Zeroizing::new(bytes.to_vec());
            s.payloads[1].keyed_digest = j.digest(&s.workspace, &s.payloads[1]);
            let rep = &mut s.metadata["representations"][1];
            rep["encoded_bytes"] = json!(bytes.len());
            rep["original_width"] = json!(2);
            rep["original_height"] = json!(2);
            rep["stored_width"] = json!(2);
            rep["stored_height"] = json!(2);
            rep["crop_in_source_pixels"] = json!({"x": 0, "y": 0, "width": 2, "height": 2});
            rep["opaque_masks_in_stored_pixels"] =
                json!([{"x": 0, "y": 0, "width": 1, "height": 1}]);
            s.appshot_meta = Some(AppshotMeta {
                tiled_dhash: None,
                pinned,
            });
            s
        };

    let s1 = make_img(&j, "pinned-only", DATE, &pinned_only_png, true);
    register(&mut j, &s1);
    commit(&mut j, s1);

    // Pinned-only payload contributes 0 unpinned bytes so ring eviction never scans unnecessarily.
    let now = canonical(&j.now()).unwrap();
    let total = integer(j.db.scalar(RING_SIZE_SQL, &[Param::Text(&now)]).unwrap()).unwrap() as u64;
    assert_eq!(
        total, 0,
        "pinned-only image must not count toward ring size"
    );

    // A deduplicated payload referenced by both a pinned and an unpinned observation is still
    // protected by the pinned reference, so RING_SIZE_SQL must exclude it too. Put the unpinned
    // shared ref strictly earlier than the purely unpinned ref so eviction order is deterministic.
    let s2 = make_img(&j, "shared-pinned", DATE, &shared_png, true);
    commit(&mut j, s2);
    let s3 = make_img(
        &j,
        "shared-unpinned",
        "2026-09-15T07:59:00.000000000Z",
        &shared_png,
        false,
    );
    let (shared_unpinned_id, _) = commit(&mut j, s3);
    let total = integer(j.db.scalar(RING_SIZE_SQL, &[Param::Text(&now)]).unwrap()).unwrap() as u64;
    assert_eq!(
        total, 0,
        "shared payload with a live pinned ref must not count toward unpinned ring size"
    );

    // Purely unpinned payload counts exactly its own byte length.
    let s4 = make_img(&j, "unpinned-only", DATE, &unpinned_png, false);
    let (unpinned_id, _) = commit(&mut j, s4);
    let total = integer(j.db.scalar(RING_SIZE_SQL, &[Param::Text(&now)]).unwrap()).unwrap() as u64;
    assert_eq!(total, unpinned_png.len() as u64);

    // Evicting down to 0 removes ONLY the purely unpinned observation's image; the shared-pinned
    // observation keeps its image link since dropping it would reclaim zero disk bytes.
    let evicted = j.evict_image_ring(0).unwrap();
    assert_eq!(evicted, vec![unpinned_id]);
    assert_eq!(
        j.item(&workspace(), &shared_unpinned_id)
            .unwrap()
            .unwrap()
            .image_availability,
        "retained"
    );
    let after = integer(j.db.scalar(RING_SIZE_SQL, &[Param::Text(&now)]).unwrap()).unwrap() as u64;
    assert_eq!(after, 0);
}
