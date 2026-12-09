use super::*;

const DELETED_MARKER: &str = "encsixdeletedquartzcanary";
const RETAINED_MARKER: &str = "survivingfixtureanchor";

fn decrypted_page_hits(journal: &Journal) -> usize {
    let pages = Zeroizing::new(
        journal
            .db
            .query("SELECT data FROM sqlite_dbpage('main') ORDER BY pgno", &[])
            .unwrap(),
    );
    let expected = integer(journal.db.scalar("PRAGMA page_count", &[]).unwrap()).unwrap();
    assert!(expected > 0);
    assert_eq!(pages.len(), expected as usize);
    marker_hits(&pages)
}

fn fts_segment_hits(journal: &Journal) -> usize {
    let blocks = Zeroizing::new(
        journal
            .db
            .query("SELECT block FROM text_search_data", &[])
            .unwrap(),
    );
    assert!(!blocks.is_empty());
    marker_hits(&blocks)
}

fn marker_hits(rows: &[Vec<Cell>]) -> usize {
    rows.iter()
        .filter(|row| {
            let [Cell::Blob(bytes)] = row.as_slice() else {
                panic!("deletion oracle expected one page or index blob");
            };
            bytes
                .windows(DELETED_MARKER.len())
                .any(|window| window == DELETED_MARKER.as_bytes())
        })
        .count()
}

fn deletion_oracle(disable_secure_delete: bool) -> (usize, usize) {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    if disable_secure_delete {
        journal.db.execute("PRAGMA secure_delete=OFF", &[]).unwrap();
        journal
            .db
            .execute(
                "INSERT INTO text_search(text_search,rank) VALUES('secure-delete',0)",
                &[],
            )
            .unwrap();
    }
    let expected_setting = i64::from(!disable_secure_delete);
    assert_eq!(
        integer(journal.db.scalar("PRAGMA secure_delete", &[]).unwrap()).unwrap(),
        expected_setting
    );
    assert_eq!(
        integer(
            journal
                .db
                .scalar(
                    "SELECT v FROM text_search_config WHERE k='secure-delete'",
                    &[]
                )
                .unwrap()
        )
        .unwrap(),
        expected_setting
    );

    // Overflow pages expose deleted content; the retained row keeps an FTS segment live.
    let body = Zeroizing::new(format!("{DELETED_MARKER} ").repeat(4096));
    let submission = submitted(&journal, &body, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    let retained = submitted(
        &journal,
        RETAINED_MARKER,
        "personal",
        "2026-09-16T08:00:00Z",
        false,
    );
    commit(&mut journal, retained);
    journal
        .db
        .execute(
            "INSERT INTO text_search(text_search) VALUES('optimize')",
            &[],
        )
        .unwrap();
    assert!(journal.checkpoint().unwrap());
    scan_encrypted(&fixture.directory, DELETED_MARKER.as_bytes());
    assert_eq!(
        search(&journal, &workspace(), DELETED_MARKER, 10)
            .unwrap()
            .len(),
        1
    );
    assert!(
        decrypted_page_hits(&journal) > 0,
        "page oracle did not see the live canary"
    );
    assert!(
        fts_segment_hits(&journal) > 0,
        "FTS oracle did not see the live canary"
    );

    let scope = Forget::Period {
        workspace: workspace(),
        start_utc: "2026-09-15T07:59:59Z".into(),
        end_utc: "2026-09-15T08:00:01Z".into(),
    };
    assert_eq!(journal.forget(&scope).unwrap(), 1);
    assert!(journal.checkpoint().unwrap());
    drop(journal);
    let journal = fixture.reopen();
    assert!(
        search(&journal, &workspace(), DELETED_MARKER, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        search(&journal, &workspace(), RETAINED_MARKER, 10)
            .unwrap()
            .len(),
        1
    );
    for table in ["observations", "payloads", "text_search"] {
        assert_eq!(count(&journal, table), 1);
    }
    scan_encrypted(&fixture.directory, DELETED_MARKER.as_bytes());
    (decrypted_page_hits(&journal), fts_segment_hits(&journal))
}

#[test]
fn forget_erases_canary_from_decrypted_pages_and_fts_segments() {
    assert_eq!(deletion_oracle(false), (0, 0));
}

#[test]
fn disabled_secure_delete_leaves_detectable_page_and_fts_remnants() {
    let (pages, segments) = deletion_oracle(true);
    assert!(
        pages > 0,
        "negative control did not expose a deleted page canary"
    );
    assert!(
        segments > 0,
        "negative control did not expose a deleted FTS canary"
    );
}

#[test]
fn retention_expires_links_then_shared_payloads_and_metadata() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, true);
    register(&mut j, &s);
    commit(&mut j, s);
    j.expire("2026-09-22T10:00:00+02:00").unwrap();
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text_availability, "retained");
    assert_eq!(rows[0].image_availability, "expired");
    assert_eq!(count(&j, "payloads"), 1);
    let s = submitted(&j, CANARY, "personal", "2026-09-20T08:00:00Z", true);
    commit(&mut j, s);
    j.expire("2026-10-15T08:00:00Z").unwrap();
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(search(&j, &workspace(), CANARY, 10).unwrap().len(), 1);
    j.expire("2026-10-20T03:00:00-05:00").unwrap();
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
}
#[test]
fn forget_is_scoped_and_leaves_other_history_intact() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let source = s.source.clone();
    commit(&mut j, s);
    let s = submitted(&j, CANARY, "personal", "2026-09-16T08:00:00Z", false);
    commit(&mut j, s);
    let scope = Forget::Period {
        workspace: workspace(),
        start_utc: "2026-09-15T09:59:59+02:00".into(),
        end_utc: "2026-09-15T10:00:01+02:00".into(),
    };
    assert_eq!(j.preview_forget(&scope).unwrap(), 1);
    assert_eq!(j.forget(&scope).unwrap(), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(search(&j, &workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(
        j.forget(&Forget::Source {
            workspace: workspace(),
            source
        })
        .unwrap(),
        1
    );
    assert!(search(&j, &workspace(), CANARY, 10).unwrap().is_empty());
    drop(j);
    assert!(f.reopen().timeline(&workspace(), 10).unwrap().is_empty());
}
#[test]
fn reads_hide_expired_references_before_maintenance_and_open_purges_them() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute(
        "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
        &[],
    )
    .unwrap();
    assert!(search(&j, &workspace(), CANARY, 10).unwrap().is_empty());
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows[0].text_availability, "expired");
    assert!(rows[0].text.is_none());
    drop(rows);
    drop(j);
    let j = f.reopen();
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    assert_eq!(count(&j, "observations"), 1);
}

#[test]
fn forget_by_source_pages_past_1000_items_and_unlinks_views() {
    let f = Fixture::new();
    let views = crate::storage::host::TempDir(
        f.directory
            .parent()
            .unwrap()
            .join(format!("fatfish-forget-views-{}", random_id().unwrap())),
    );
    fs::create_dir_all(&views.0).unwrap();

    let mut j = f.create_with_views(views.0.clone());
    let first = submitted(&j, "forgetpage0", "personal", DATE, false);
    let source = first.source.clone();
    register(&mut j, &first);

    j.begin_batch(8 * 1024 * 1024).unwrap();
    let mut ids = Vec::with_capacity(1001);
    ids.push(commit(&mut j, first).0);
    for i in 1..1001usize {
        let s = submitted(&j, &format!("forgetpage{i}"), "personal", DATE, false);
        ids.push(commit(&mut j, s).0);
    }
    j.commit_batch().unwrap();
    assert_eq!(count(&j, "observations"), 1001);

    let mut sorted_ids = ids.clone();
    sorted_ids.sort();
    let checked = [&sorted_ids[0], &sorted_ids[999], &sorted_ids[1000]];
    for id in checked {
        fs::write(views.0.join(format!("{id}.webp")), b"synthetic-view").unwrap();
    }

    let (items, gaps) = j
        .forget_counted(&Forget::Source {
            workspace: workspace(),
            source,
        })
        .unwrap();
    assert_eq!((items, gaps), (1001, 0));
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    for id in checked {
        assert!(
            !views.0.join(format!("{id}.webp")).exists(),
            "view file for forgotten observation {id} was not unlinked"
        );
    }
}

#[test]
fn forget_all_rebuilds_fts_and_erases_all_shadow_tables_and_pages() {
    let f = Fixture::new();
    let mut j = f.create();
    let first = submitted(
        &j,
        &format!("{DELETED_MARKER} alpha"),
        "personal",
        DATE,
        false,
    );
    register(&mut j, &first);
    j.begin_batch(8 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 1..60usize {
        let s = submitted(
            &j,
            &format!("{DELETED_MARKER} body {i} {}", "token ".repeat(64)),
            "personal",
            DATE,
            false,
        );
        commit(&mut j, s);
    }
    j.commit_batch().unwrap();
    assert!(j.checkpoint().unwrap());
    assert!(decrypted_page_hits(&j) > 0);
    assert!(fts_segment_hits(&j) > 0);

    assert_eq!(j.forget(&Forget::All).unwrap(), 60);
    assert!(j.checkpoint().unwrap());
    drop(j);

    let mut j = f.reopen();
    for table in [
        "observations",
        "observation_payloads",
        "payloads",
        "text_search",
        "text_search_content",
        "text_search_docsize",
        "text_search_idx",
    ] {
        assert_eq!(
            count(&j, table),
            0,
            "{table} must be empty after forget --all"
        );
    }
    // `text_search_data` holds only FTS5's 2 empty structure sentinel rows (id <= 10), zero segments.
    assert_eq!(
        integer(
            j.db.scalar("SELECT count(*) FROM text_search_data WHERE id>10", &[])
                .unwrap()
        )
        .unwrap(),
        0,
        "text_search_data must have zero segment blocks after forget --all"
    );
    assert_eq!(
        integer(
            j.db.scalar(
                "SELECT v FROM text_search_config WHERE k='secure-delete'",
                &[],
            )
            .unwrap()
        )
        .unwrap(),
        1,
        "rebuild must re-apply FTS5 secure-delete=1"
    );
    assert_eq!(decrypted_page_hits(&j), 0);
    assert_eq!(fts_segment_hits(&j), 0);
    scan_encrypted(&f.directory, DELETED_MARKER.as_bytes());

    // Subsequent writes and FTS queries continue working normally on the rebuilt table.
    let fresh = submitted(&j, RETAINED_MARKER, "personal", DATE, false);
    commit(&mut j, fresh);
    assert_eq!(
        search(&j, &workspace(), RETAINED_MARKER, 10).unwrap().len(),
        1
    );
}

#[test]
fn forget_source_interrupted_mid_way_keeps_committed_chunks() {
    use super::super::evict::FORGET_CHUNK_LIMIT;

    let f = Fixture::new();
    let views = crate::storage::host::TempDir(
        f.directory
            .parent()
            .unwrap()
            .join(format!("fatfish-chunk-views-{}", random_id().unwrap())),
    );
    fs::create_dir_all(&views.0).unwrap();

    let total = FORGET_CHUNK_LIMIT * 2 + 37;
    let mut j = f.create_with_views(views.0.clone());
    let first = submitted(&j, "chunkforget0", "personal", DATE, false);
    let source = first.source.clone();
    register(&mut j, &first);
    j.begin_batch(8 * 1024 * 1024).unwrap();
    let mut ids = Vec::with_capacity(total);
    ids.push(commit(&mut j, first).0);
    for i in 1..total {
        let s = submitted(&j, &format!("chunkforget{i}"), "personal", DATE, false);
        ids.push(commit(&mut j, s).0);
    }
    j.commit_batch().unwrap();
    for id in &ids {
        fs::write(views.0.join(format!("{id}.webp")), b"v").unwrap();
    }

    // Interrupt immediately after the first committed chunk.
    j.inject_storage_fault("delete_after_chunk");
    let scope = Forget::Source {
        workspace: workspace(),
        source,
    };
    assert!(j.forget(&scope).is_err());

    // Progress from chunk 1 is durably committed and consistent (no orphaned payloads or FTS rows).
    let expected_remaining = (total - FORGET_CHUNK_LIMIT) as i64;
    assert_eq!(count(&j, "observations"), expected_remaining);
    assert_eq!(count(&j, "payloads"), expected_remaining);
    assert_eq!(count(&j, "text_search"), expected_remaining);
    assert_eq!(
        j.db.scalar("SELECT count(*) FROM pragma_foreign_key_check", &[])
            .unwrap(),
        Cell::Integer(0)
    );
    let remaining_views = fs::read_dir(&views.0).unwrap().count();
    assert_eq!(remaining_views, total - FORGET_CHUNK_LIMIT);

    // Reopen and finish draining the remaining chunks cleanly.
    drop(j);
    let mut j = Journal::open_clocked(
        &f.cipher,
        &f.directory,
        f.key.as_ref(),
        false,
        None,
        Some(views.0.clone()),
    )
    .unwrap();
    assert_eq!(j.forget(&scope).unwrap(), expected_remaining as u64);
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    assert_eq!(fs::read_dir(&views.0).unwrap().count(), 0);
}

#[test]
fn forget_brief_item_unlinks_linked_child_image_views() {
    let f = Fixture::new();
    let views = crate::storage::host::TempDir(
        f.directory
            .parent()
            .unwrap()
            .join(format!("fatfish-brief-views-{}", random_id().unwrap())),
    );
    fs::create_dir_all(&views.0).unwrap();

    let mut j = f.create_with_views(views.0.clone());
    let brief_sub = submitted(&j, "task brief root", "personal", DATE, false);
    register(&mut j, &brief_sub);
    let (brief_id, _) = commit(&mut j, brief_sub);
    let sub1 = submitted(&j, "child frame 1", "personal", DATE, false);
    let (child_webp, _) = commit(&mut j, sub1);
    let sub2 = submitted(&j, "child frame 2", "personal", DATE, false);
    let (child_png, _) = commit(&mut j, sub2);
    let sub3 = submitted(&j, "unrelated note", "personal", DATE, false);
    let (unrelated, _) = commit(&mut j, sub3);

    j.db.execute(
        "INSERT INTO sessions(session_id,workspace_id,slug,status,mode,brief_item_id,created_at,updated_at,committed_at) \
         VALUES('sess-brief-1','personal','slug-1','committed','walkthrough',?1,?2,?2,?2)",
        &[Param::Text(&brief_id), Param::Text(DATE)],
    )
    .unwrap();
    for child in [&child_webp, &child_png] {
        j.db.execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES('sess-brief-1',?1,NULL,'evidence','frame',?2)",
            &[Param::Text(child), Param::Text(DATE)],
        )
        .unwrap();
    }

    let brief_view = views.0.join(format!("{brief_id}.webp"));
    let child_webp_view = views.0.join(format!("{child_webp}.webp"));
    let child_png_view = views.0.join(format!("{child_png}.png"));
    let unrelated_view = views.0.join(format!("{unrelated}.webp"));
    for path in [
        &brief_view,
        &child_webp_view,
        &child_png_view,
        &unrelated_view,
    ] {
        fs::write(path, b"synthetic-decrypted-view").unwrap();
    }

    let forgot = j
        .forget(&Forget::Item {
            workspace: workspace(),
            observation_id: brief_id.clone(),
        })
        .unwrap();
    assert_eq!(forgot, 3);
    assert_eq!(count(&j, "observations"), 1);
    assert!(!brief_view.exists(), "brief view must be unlinked");
    assert!(
        !child_webp_view.exists(),
        "linked child .webp view must be unlinked on forget --id <brief>"
    );
    assert!(
        !child_png_view.exists(),
        "linked child .png view must be unlinked on forget --id <brief>"
    );
    assert!(unrelated_view.exists(), "unrelated view must remain intact");
}

#[test]
fn indexed_forget_item_preview_deduplicates_self_link_and_filters_expired_children() {
    use crate::clock::ManualClock;

    let f = Fixture::new();
    let mut j = f.create();
    let brief_at = "2026-09-15T10:00:00.000000000Z";
    let child1_at = "2026-09-15T08:00:00.000000000Z";
    let child2_at = "2026-09-15T12:00:00.000000000Z";
    let expired_at = "2026-09-15T07:00:00.000000000Z";

    let brief_sub = submitted(&j, "indexed preview brief", "personal", brief_at, false);
    register(&mut j, &brief_sub);
    let (brief_id, _) = commit(&mut j, brief_sub);
    let s1 = submitted(&j, "indexed preview child1", "personal", child1_at, false);
    let (child1_id, _) = commit(&mut j, s1);
    let s2 = submitted(&j, "indexed preview child2", "personal", child2_at, false);
    let (child2_id, _) = commit(&mut j, s2);
    let s3 = submitted(&j, "indexed preview exp", "personal", expired_at, false);
    let (expired_child_id, _) = commit(&mut j, s3);
    let s4 = submitted(&j, "indexed preview plain", "personal", child2_at, false);
    let (plain_id, _) = commit(&mut j, s4);

    j.db.execute(
        "INSERT INTO sessions(session_id,workspace_id,slug,status,mode,brief_item_id,created_at,updated_at,committed_at) \
         VALUES('sess-prev-1','personal','slug-prev','committed','walkthrough',?1,?2,?2,?2)",
        &[Param::Text(&brief_id), Param::Text(brief_at)],
    )
    .unwrap();
    // Self-link ('produced' -> brief_id) must be deduplicated by UNION; duplicate child links too.
    for (item_id, rel) in [
        (&brief_id, "produced"),
        (&child1_id, "evidence"),
        (&child1_id, "cited"),
        (&child2_id, "pinned"),
        (&expired_child_id, "evidence"),
    ] {
        j.db.execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES('sess-prev-1',?1,NULL,?2,'cap',?3)",
            &[
                Param::Text(item_id),
                Param::Text(rel),
                Param::Text(brief_at),
            ],
        )
        .unwrap();
    }
    // Mark one linked child already due for expiry.
    j.db.execute(
        "UPDATE observations SET expires_at_utc='2026-09-15T09:00:00.000000000Z' WHERE observation_id=?1",
        &[Param::Text(&expired_child_id)],
    )
    .unwrap();

    // Journal::preview_forget counts all 4 rows currently in observations (deduplicated).
    let brief_scope = Forget::Item {
        workspace: workspace(),
        observation_id: brief_id.clone(),
    };
    let plain_scope = Forget::Item {
        workspace: workspace(),
        observation_id: plain_id.clone(),
    };
    let missing_scope = Forget::Item {
        workspace: workspace(),
        observation_id: "00000000-0000-4000-8000-ffffffffffff".into(),
    };
    assert_eq!(j.preview_forget(&brief_scope).unwrap(), 4);
    assert_eq!(j.preview_forget(&plain_scope).unwrap(), 1);
    assert_eq!(j.preview_forget(&missing_scope).unwrap(), 0);
    drop(j);

    // Snapshot::preview_forget at 2026-09-15T13:00:00Z excludes the expired child (count=3)
    // and computes min/max wall_start_utc across brief + live children.
    let snap_ns = schema::wall_ns("2026-09-15T13:00:00Z").unwrap() as u64;
    let snap = Snapshot::open_with(
        &f.cipher,
        &f.directory,
        f.key.as_ref(),
        Box::new(ManualClock::new(snap_ns)),
    )
    .unwrap();
    assert_eq!(
        snap.preview_forget(&brief_scope).unwrap(),
        (3, 0, Some(child1_at.into()), Some(child2_at.into()))
    );
    assert_eq!(
        snap.preview_forget(&plain_scope).unwrap(),
        (1, 0, Some(child2_at.into()), Some(child2_at.into()))
    );
    assert_eq!(
        snap.preview_forget(&missing_scope).unwrap(),
        (0, 0, None, None)
    );
}

#[test]
fn forget_records_30_day_feeder_tombstones_bumps_feed_epoch_and_expiry_sweeps_them() {
    use crate::clock::ManualClock;
    use crate::engine::Item;
    use std::rc::Rc;

    const DAY_NS: u64 = 86_400 * 1_000_000_000;
    let base_ns = schema::wall_ns("2026-10-01T00:00:00Z").unwrap() as u64;
    let clock = Rc::new(ManualClock::new(base_ns));
    let f = Fixture::new();
    let ws = WorkspaceId::parse("agents").unwrap();
    let src_of = |feeder: Feeder| -> SourceId {
        SourceId::parse(match feeder {
            Feeder::Git => "00000000-0000-4000-8000-000000000044",
            Feeder::Note => "00000000-0000-4000-8000-000000000045",
            Feeder::Window => "00000000-0000-4000-8000-000000000046",
            Feeder::Shell => "00000000-0000-4000-8000-000000000047",
            Feeder::Transcript => "00000000-0000-4000-8000-000000000048",
            Feeder::Codex => "00000000-0000-4000-8000-000000000049",
            Feeder::Cursor => "00000000-0000-4000-8000-00000000004a",
        })
        .unwrap()
    };

    let mut j = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        true,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    for feeder in [
        Feeder::Git,
        Feeder::Note,
        Feeder::Window,
        Feeder::Shell,
        Feeder::Transcript,
        Feeder::Codex,
        Feeder::Cursor,
    ] {
        let src = src_of(feeder);
        let approved = json!({
            "source_id": src.as_str(),
            "kind": "agent",
            "identity_method": "agent_feeder",
            "agent": {"feeder": feeder},
            "approved_label": null,
            "approved_locator": null,
        });
        j.register_source(&ws, &src, &approved).unwrap();
    }

    // Initial sync_token has feed_epoch == 0 (no DDL change; absent key defaults to 0).
    let (owner, seq0, epoch0) = j.sync_token().unwrap();
    assert!((8..=128).contains(&owner.len()));
    assert_eq!((seq0, epoch0), (1, 0));

    // Consent update bumps feed_epoch atomically.
    j.store_source_consent(r#"{"v":1,"sources":{"git":"enabled"}}"#)
        .unwrap();
    assert_eq!(j.sync_token().unwrap(), (owner.clone(), 1, 1));

    let store_ref = |j: &mut Journal, feeder: Feeder, reference: &str, text: &str| -> String {
        let sub_id = j.ref_submission_id(feeder, reference);
        let item = Item::new(Some(reference), Some("repo")).unwrap();
        let now = j.wall_now_ns();
        let sub = j
            .agent_text_submission(
                &ws,
                &src_of(feeder),
                feeder,
                sub_id,
                text,
                &item,
                now,
                now + 1,
                1,
                2,
            )
            .unwrap();
        commit(j, sub).0
    };

    let git_id = store_ref(&mut j, Feeder::Git, "sha-git-1", "git secret ref canary");
    let note_id = store_ref(&mut j, Feeder::Note, "note-ref-1", "note plain canary");
    let win_id = store_ref(&mut j, Feeder::Window, "win-ref-1", "window plain canary");
    let _shell_id = store_ref(&mut j, Feeder::Shell, "shell-ref-1", "shell cmd canary");
    let _tx_id = store_ref(&mut j, Feeder::Transcript, "tx-ref-1", "claude tx canary");
    let _codex_id = store_ref(&mut j, Feeder::Codex, "codex-ref-1", "codex prompt canary");
    let _cursor_id = store_ref(
        &mut j,
        Feeder::Cursor,
        "cursor-ref-1",
        "cursor prompt canary",
    );
    assert_eq!(j.sync_token().unwrap(), (owner.clone(), 8, 1));

    // 1. Forget::Item on git records a 30-day tombstone and bumps feed_epoch.
    assert_eq!(
        j.forget(&Forget::Item {
            workspace: ws.clone(),
            observation_id: git_id,
        })
        .unwrap(),
        1
    );
    assert_eq!(j.sync_token().unwrap(), (owner.clone(), 8, 2));
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Git), Feeder::Git, "sha-git-1")
            .unwrap()
    );

    // 2. Forget::Item on note records a tombstone (so feed-markdown won't re-import);
    // window must NOT create a tombstone. Both still bump feed_epoch.
    assert_eq!(
        j.forget(&Forget::Item {
            workspace: ws.clone(),
            observation_id: note_id,
        })
        .unwrap(),
        1
    );
    assert_eq!(
        j.forget(&Forget::Item {
            workspace: ws.clone(),
            observation_id: win_id,
        })
        .unwrap(),
        1
    );
    assert_eq!(j.sync_token().unwrap(), (owner.clone(), 8, 4));
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Note), Feeder::Note, "note-ref-1")
            .unwrap()
    );
    assert!(
        !j.is_ref_tombstoned(&src_of(Feeder::Window), Feeder::Window, "win-ref-1")
            .unwrap()
    );

    // 3. Forget::Source on codex and Forget::Ref on shell both record tombstones.
    assert_eq!(
        j.forget(&Forget::Source {
            workspace: ws.clone(),
            source: src_of(Feeder::Codex),
        })
        .unwrap(),
        1
    );
    assert_eq!(
        j.forget(&Forget::Ref {
            workspace: ws.clone(),
            reference: "shell-ref-1".into(),
        })
        .unwrap(),
        1
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Codex), Feeder::Codex, "codex-ref-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Shell), Feeder::Shell, "shell-ref-1")
            .unwrap()
    );

    // 4. Advance 10 days, then Forget::All records tombstones for remaining transcript & cursor
    // items with a 10-day-later expiry (day 40) while preserving earlier day-30 tombstones.
    clock.advance(10 * DAY_NS);
    assert_eq!(j.forget(&Forget::All).unwrap(), 2);
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Transcript), Feeder::Transcript, "tx-ref-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Cursor), Feeder::Cursor, "cursor-ref-1")
            .unwrap()
    );
    let tombstone_rows = |j: &Journal| -> i64 {
        integer(
            j.db.scalar(
                "SELECT count(*) FROM schema_meta WHERE key>='tombstone:' AND key<'tombstone;'",
                &[],
            )
            .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(tombstone_rows(&j), 6);

    // Tombstone keys in schema_meta must contain zero raw ref text (only opaque keyed UUIDs).
    let keys =
        j.db.query(
            "SELECT key FROM schema_meta WHERE key>='tombstone:' AND key<'tombstone;'",
            &[],
        )
        .unwrap();
    for row in &keys {
        let k = text(&row[0]).unwrap();
        for raw_ref in [
            "sha-git-1",
            "note-ref-1",
            "shell-ref-1",
            "tx-ref-1",
            "codex-ref-1",
            "cursor-ref-1",
        ] {
            assert!(!k.contains(raw_ref), "raw ref leaked in tombstone key: {k}");
        }
    }

    // 5. Advance to day 31: timed day-0 tombstones (git, codex) expire immediately and are
    // physically swept by `expire_if_due`; untimed sources (note, shell) keep non-expiring
    // tombstones so forgotten commands/Markdown never resurrect; day-10 tombstones survive.
    clock.advance(21 * DAY_NS);
    assert!(
        !j.is_ref_tombstoned(&src_of(Feeder::Git), Feeder::Git, "sha-git-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Note), Feeder::Note, "note-ref-1")
            .unwrap(),
        "untimed note tombstones must not expire after 30 days"
    );
    assert!(
        !j.is_ref_tombstoned(&src_of(Feeder::Codex), Feeder::Codex, "codex-ref-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Shell), Feeder::Shell, "shell-ref-1")
            .unwrap(),
        "untimed shell tombstones must not expire after 30 days"
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Transcript), Feeder::Transcript, "tx-ref-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Cursor), Feeder::Cursor, "cursor-ref-1")
            .unwrap()
    );

    let now_day31 = wall_utc(clock.wall_ns());
    j.expire_if_due(&now_day31).unwrap();
    assert_eq!(
        tombstone_rows(&j),
        4,
        "expire_if_due must sweep expired timed tombstones while keeping active timed + permanent untimed tombstones"
    );

    // Advance to day 41: remaining 2 timed tombstones are swept too; permanent note + shell tombstones and feed_epoch stay intact.
    let epoch_before_sweep = j.sync_token().unwrap().2;
    clock.advance(10 * DAY_NS);
    let now_day41 = wall_utc(clock.wall_ns());
    j.expire_if_due(&now_day41).unwrap();
    assert_eq!(tombstone_rows(&j), 2);
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Note), Feeder::Note, "note-ref-1")
            .unwrap()
    );
    assert!(
        j.is_ref_tombstoned(&src_of(Feeder::Shell), Feeder::Shell, "shell-ref-1")
            .unwrap()
    );
    assert_eq!(j.sync_token().unwrap().2, epoch_before_sweep);
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )
        .unwrap(),
        Cell::Text("6".into())
    );
}
