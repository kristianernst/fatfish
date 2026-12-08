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
        journal
            .search(&workspace(), DELETED_MARKER, 10)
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
    assert_eq!(journal.forget(&scope, || Ok(())).unwrap(), 1);
    assert!(journal.checkpoint().unwrap());
    drop(journal);
    let journal = fixture.reopen();
    assert!(
        journal
            .search(&workspace(), DELETED_MARKER, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        journal
            .search(&workspace(), RETAINED_MARKER, 10)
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
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    j.expire("2026-10-20T03:00:00-05:00").unwrap();
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
}
#[test]
fn forget_is_scoped_and_cancels_pending_work_before_deletion() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let source = s.source.clone();
    commit(&mut j, s);
    let s = submitted(&j, CANARY, "personal", "2026-09-16T08:00:00Z", false);
    commit(&mut j, s);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    let scope = Forget::Period {
        workspace: workspace(),
        start_utc: "2026-09-15T09:59:59+02:00".into(),
        end_utc: "2026-09-15T10:00:01+02:00".into(),
    };
    assert_eq!(j.preview_forget(&scope).unwrap(), 1);
    let invalidated = Counter::new(false);
    assert_eq!(
        j.forget(&scope, || {
            invalidated.set(true);
            Ok(())
        })
        .unwrap(),
        1
    );
    assert!(invalidated.get());
    assert_eq!(
        j.commit_accepted(&id, &allow),
        Some(Outcome::RevokedInFlight(GapReason::SourceChanged))
    );
    assert!(j.commit_accepted(&id, &allow).is_none());
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(
        j.forget(
            &Forget::Source {
                workspace: workspace(),
                source
            },
            || Ok(())
        )
        .unwrap(),
        1
    );
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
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
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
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

    let mut j = f.create();
    j.set_views_dir(Some(views.0.clone()));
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
        .forget_counted(
            &Forget::Source {
                workspace: workspace(),
                source,
            },
            || Ok(()),
        )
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
