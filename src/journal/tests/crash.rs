use super::*;

#[test]
fn crash_child() {
    let Ok(directory) = std::env::var("FATFISH_CRASH_DIRECTORY") else {
        return;
    };
    let point = std::env::var("FATFISH_CRASH_POINT").unwrap();
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let mut j = Journal::open_with(&cipher, Path::new(&directory), key.as_ref(), false).unwrap();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    if point == "capacity" {
        j.fault = Some(Fault {
            point: "capacity",
            crash: true,
        });
    }
    if point == "after_payloads" {
        j.fault = Some(Fault {
            point: "after_payloads",
            crash: true,
        });
    }
    j.commit_accepted(&id, &allow);
    kill_test_process();
}
#[test]
fn process_crash_before_during_after_commit_recovers_atomically() {
    for point in ["capacity", "after_payloads", "after_commit"] {
        let f = Fixture::new();
        let mut j = f.create();
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        drop(j);
        let dir = f.directory.to_str().unwrap();
        spawn_crash_child(
            "journal::tests::crash::crash_child",
            &[
                ("FATFISH_CRASH_DIRECTORY", dir),
                ("FATFISH_CRASH_POINT", point),
            ],
            f.key.as_ref(),
        );
        let j = f.reopen();
        let expected = i64::from(point == "after_commit");
        assert_eq!(count(&j, "observations"), expected);
        assert_eq!(count(&j, "payloads"), expected);
        assert_eq!(count(&j, "text_search"), expected);
        assert_eq!(
            j.db.scalar("SELECT count(*) FROM pragma_foreign_key_check", &[])
                .unwrap(),
            Cell::Integer(0)
        );
        scan_encrypted(&f.directory, CANARY.as_bytes());
    }
}
