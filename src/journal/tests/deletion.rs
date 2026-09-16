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
