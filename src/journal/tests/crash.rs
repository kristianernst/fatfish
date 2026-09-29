use super::*;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;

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
    if point == "resume_after_commit" {
        j.fault = Some(Fault {
            point: "resume_after_commit",
            crash: true,
        });
    }
    j.persist_resume().unwrap();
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
    for point in [
        "capacity",
        "after_payloads",
        "after_commit",
        "resume_after_commit",
    ] {
        let f = Fixture::new();
        let mut j = f.create();
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        drop(j);
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "journal::tests::crash::crash_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("FATFISH_CRASH_DIRECTORY", &f.directory)
        .env("FATFISH_CRASH_POINT", point)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        close_inherited(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(f.key.as_ref())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGKILL),
            "point={point} code={:?} signal={:?} stderr={}",
            output.status.code(),
            output.status.signal(),
            String::from_utf8_lossy(&output.stderr)
        );
        let j = f.reopen();
        assert!(j.is_paused());
        if point == "resume_after_commit" {
            assert_eq!(
                j.db.scalar("SELECT paused FROM control_state WHERE singleton=1", &[])
                    .unwrap(),
                Cell::Integer(0)
            );
        }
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
