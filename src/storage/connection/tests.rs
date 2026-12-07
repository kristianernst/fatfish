use super::*;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Absolute CARGO_TARGET_DIR is kept. Cargo chdirs to the package root
        // before the test, so a relative value resolves against cwd, which
        // equals the manifest dir under cargo test. Unset or empty keeps
        // <manifest>/target.
        let parent = match std::env::var_os("CARGO_TARGET_DIR") {
            Some(dir) if !dir.is_empty() => {
                let path = PathBuf::from(&dir);
                let root = if path.is_absolute() {
                    path
                } else {
                    std::env::current_dir().unwrap().join(path)
                };
                root.join("sqlcipher-test")
            }
            _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("target/sqlcipher-test"),
        };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&parent)
            .unwrap();
        let directory = parent.join(format!(
            "fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&directory).unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join("encrypted.db"))
            .unwrap();
        Self(directory)
    }

    fn path(&self) -> PathBuf {
        self.0.join("encrypted.db")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn parameter_binding_preserves_types_and_never_interprets_values() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    drop(cipher);
    let text = "synthetic '); DROP TABLE bindings;--\0 λ 🐟";
    let blob = b"\0\xFFsynthetic\0";
    db.execute("CREATE TABLE bindings(t TEXT, b BLOB, i INTEGER, n)", &[])
        .unwrap();
    db.execute(
        "INSERT INTO bindings VALUES(?1,?2,?3,NULL)",
        &[
            Param::Text(text),
            Param::Blob(blob),
            Param::Integer(i64::MIN),
        ],
    )
    .unwrap();
    assert_eq!(
        db.query("SELECT * FROM bindings", &[]).unwrap(),
        vec![vec![
            Cell::Text(text.into()),
            Cell::Blob(blob.to_vec()),
            Cell::Integer(i64::MIN),
            Cell::Null
        ]]
    );
    assert_eq!(
        db.query("SELECT ?1,?2", &[Param::Text(""), Param::Blob(&[])])
            .unwrap(),
        vec![vec![Cell::Text(String::new()), Cell::Blob(Vec::new())]]
    );
    assert_eq!(
        db.execute(
            "INSERT INTO bindings(t) VALUES(?1); DELETE FROM bindings",
            &[Param::Text("synthetic")]
        ),
        Err("multiple_sql_statements".into())
    );
    assert_eq!(
        db.execute("INSERT INTO bindings(t) VALUES(?1)", &[]),
        Err("parameter_count".into())
    );
    assert_eq!(
        db.scalar("SELECT count(*) FROM bindings", &[]).unwrap(),
        Cell::Integer(1)
    );
}

#[test]
fn connection_accepts_capture_caps_and_bounds_results() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    let text = "a".repeat(MAX_TEXT_BYTES);
    let blob = vec![0x56; MAX_BLOB_BYTES];
    db.execute("CREATE TABLE caps(t TEXT, b BLOB)", &[])
        .unwrap();
    db.execute(
        "INSERT INTO caps VALUES(?1,?2)",
        &[Param::Text(&text), Param::Blob(&blob)],
    )
    .unwrap();
    assert_eq!(
        db.query("SELECT t,b FROM caps", &[]).unwrap(),
        vec![vec![Cell::Text(text), Cell::Blob(blob)]]
    );
    assert_eq!(
        db.query("SELECT ?1", &[Param::Text(&"a".repeat(MAX_TEXT_BYTES + 1))]),
        Err("parameter_limit".into())
    );
    assert_eq!(
        db.query("SELECT ?1", &[Param::Blob(&vec![0; MAX_BLOB_BYTES + 1])]),
        Err("parameter_limit".into())
    );
    assert_eq!(
        db.query("SELECT zeroblob(4194305)", &[]),
        Err("value_limit".into())
    );
    assert_eq!(db.query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1001) SELECT x FROM n", &[]), Err("row_limit".into()));
    assert_eq!(db.query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<5) SELECT zeroblob(4194304) FROM n", &[]), Err("result_limit".into()));
}

#[test]
fn wrong_and_missing_keys_never_change_or_create_a_store() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let wrong = StorageProbe::random_key().unwrap();
    let path = fixture.path();
    let db = cipher.open(&path, key.as_slice(), false).unwrap();
    db.execute("CREATE TABLE canary(body TEXT)", &[]).unwrap();
    db.execute(
        "INSERT INTO canary VALUES(?1)",
        &[Param::Text("fatfishsynthetickeycanary38b06")],
    )
    .unwrap();
    drop(db);
    let before = StorageProbe::file_hash(&path).unwrap();
    assert!(
        matches!(cipher.open(&path, wrong.as_slice(), false), Err(reason) if reason == "sqlite_query_26")
    );
    assert_eq!(StorageProbe::file_hash(&path).unwrap(), before);
    assert!(
        matches!(cipher.open(&path, &[], false), Err(reason) if reason == "key_must_be_32_bytes")
    );
    // api.connection does not canonicalize (a symlinked parent is sqlite_open_14).
    // Same parent rewrite as keyed().
    let unkeyed = cipher
        .api
        .connection(&super::canonical_store_path(&path), true)
        .unwrap();
    assert_eq!(
        unkeyed.query("SELECT count(*) FROM sqlite_schema", &[]),
        Err("sqlite_query_26".into())
    );
    drop(unkeyed);
    assert_eq!(StorageProbe::file_hash(&path).unwrap(), before);
    let writer = cipher.open(&path, key.as_slice(), false).unwrap();
    assert_eq!(
        writer.scalar("PRAGMA auto_vacuum", &[]).unwrap(),
        Cell::Integer(2)
    );
    drop(writer);
    assert_eq!(StorageProbe::file_hash(&path).unwrap(), before);
    let nonexistent = fixture.0.join("must-not-exist.db");
    assert!(cipher.open(&nonexistent, key.as_slice(), false).is_err());
    assert!(!nonexistent.exists());
    let reopened = cipher.open(&path, key.as_slice(), true).unwrap();
    assert_eq!(
        reopened.scalar("SELECT count(*) FROM canary", &[]).unwrap(),
        Cell::Integer(1)
    );
    assert!(reopened.execute("DELETE FROM canary", &[]).is_err());
}

#[test]
fn full_wal_and_memory_temporary_work_hold_at_runtime() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    for (pragma, expected) in [
        ("temp_store", 2),
        ("secure_delete", 1),
        ("foreign_keys", 1),
        ("synchronous", 2),
        ("cache_size", -32768),
        ("mmap_size", 0),
        ("max_page_count", 2097152),
        ("auto_vacuum", 2),
        ("wal_autocheckpoint", 0),
    ] {
        assert_eq!(
            db.scalar(&format!("PRAGMA {pragma}"), &[]).unwrap(),
            Cell::Integer(expected)
        );
    }
    assert_eq!(
        db.scalar("PRAGMA journal_mode", &[]).unwrap(),
        Cell::Text("wal".into())
    );
    db.execute("CREATE TABLE sorting(body TEXT)", &[]).unwrap();
    db.execute("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<5000) INSERT INTO sorting SELECT printf('%08d',x) || hex(zeroblob(256)) FROM n", &[]).unwrap();
    let plan = db
        .query(
            "EXPLAIN QUERY PLAN SELECT body FROM sorting ORDER BY body DESC LIMIT 10",
            &[],
        )
        .unwrap();
    assert!(
        plan.iter()
            .flatten()
            .any(|cell| matches!(cell, Cell::Text(text) if text.contains("USE TEMP B-TREE")))
    );
    assert_eq!(
        db.query("SELECT body FROM sorting ORDER BY body DESC LIMIT 10", &[])
            .unwrap()
            .len(),
        10
    );
    db.execute("CREATE TEMP TABLE temporary(body BLOB)", &[])
        .unwrap();
    db.execute("INSERT INTO temporary VALUES(zeroblob(4194304))", &[])
        .unwrap();
    assert!(
        matches!(db.scalar("SELECT count(*) FROM sqlite_dbpage", &[]).unwrap(), Cell::Integer(count) if count > 0)
    );
    let mut files: Vec<_> = fs::read_dir(&fixture.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(
        files,
        ["encrypted.db", "encrypted.db-shm", "encrypted.db-wal"]
    );
}

#[test]
fn linked_self_check_matches_pin() {
    let pin: Value = serde_json::from_str(BUILD).unwrap();
    let report = StorageProbe::inspect_linked().unwrap();
    assert_eq!(report["backend"], "linked");
    assert_eq!(report["build_pinned"], true);
    assert_eq!(report["storage_test_eligible"], true);
    assert!(
        report["cipher_version"]
            .as_str()
            .unwrap()
            .starts_with("4.19.0")
    );
    assert_eq!(report["sqlite_version"], "3.53.4");
    assert_eq!(report["sqlite_source_id"], pin["sqlite_source_id"]);
    assert_eq!(
        pin["linked"]["amalgamation_sha256"],
        env!("FATFISH_SQLCIPHER_AMALGAMATION_SHA256")
    );
}

#[test]
fn linked_self_check_fails_closed_on_altered_pin() {
    let pin: Value = serde_json::from_str(BUILD).unwrap();
    assert!(VerifiedCipher::linked_pinned(&pin).is_ok());
    let host = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "other"
    };
    let mutations: [(&[&str], Value); 3] = [
        (&["sqlite_source_id"], json!("2026-01-01 00:00:00 altered")),
        (&["candidate_version"], json!("4.18.0")),
        (&["linked", "crypto", host], json!("libtomcrypt")),
    ];
    for (path, value) in mutations {
        let mut altered = pin.clone();
        *path.iter().fold(&mut altered, |v, k| &mut v[*k]) = value;
        assert!(
            matches!(VerifiedCipher::linked_pinned(&altered), Err(reason) if reason == "sqlcipher_build_not_verified")
        );
    }
    let mut altered = pin.clone();
    altered["required_compile_options"]
        .as_array_mut()
        .unwrap()
        .push(json!("ENABLE_LOAD_EXTENSION"));
    assert!(
        matches!(VerifiedCipher::linked_pinned(&altered), Err(reason) if reason == "sqlcipher_build_not_verified")
    );
}

#[test]
fn linked_compile_options_are_exact() {
    let pin: Value = serde_json::from_str(BUILD).unwrap();
    let expected: BTreeSet<&str> = pin["linked"]["defines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|define| define.as_str()?.strip_prefix("SQLITE_"))
        .collect();
    let report = StorageProbe::inspect_linked().unwrap();
    let features: BTreeSet<&str> = report["compile_options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|option| {
            [
                "ENABLE_",
                "OMIT_",
                "HAS_",
                "EXTRA_",
                "TEMP_STORE",
                "THREADSAFE",
            ]
            .iter()
            .any(|prefix| option.starts_with(prefix))
        })
        .collect();
    assert_eq!(features, expected);
    for required in [
        "TEMP_STORE=3",
        "OMIT_LOAD_EXTENSION",
        "ENABLE_FTS5",
        "HAS_CODEC",
        "THREADSAFE=1",
    ] {
        assert!(features.contains(required), "{required}");
    }
    assert!(
        !features
            .iter()
            .any(|o| o.starts_with("ENABLE_LOAD_EXTENSION"))
    );
}

#[test]
fn linked_has_no_load_extension_and_no_attach() {
    let cipher = VerifiedCipher::linked().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    assert!(db.query("SELECT load_extension('x')", &[]).is_err());
    assert!(
        db.execute("ATTACH DATABASE ':memory:' AS other", &[])
            .is_err()
    );
}

#[test]
fn a_symlinked_parent_opens_but_a_symlinked_store_is_refused() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    drop(cipher.open(&fixture.path(), key.as_slice(), false).unwrap());
    // SQLITE_OPEN_NOFOLLOW refuses a symlink in any component (sqlite_open_14),
    // so `open` goes through the canonical directory (macOS /var -> /private/var).
    let parent = fixture.0.join("parent");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let through = parent.join("encrypted.db");
    let raw = cipher.api.connection(&through, true).err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
    assert!(cipher.open(&through, key.as_slice(), false).is_ok());
    // The store itself as a symlink: refused before SQLite, and by NOFOLLOW below it.
    let store = fixture.0.join("store.db");
    std::os::unix::fs::symlink(fixture.path(), &store).unwrap();
    let opened = cipher.open(&store, key.as_slice(), true).err();
    assert_eq!(opened.as_deref(), Some("reserved_database_required"));
    let raw = cipher.api.connection(&store, true).err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
}

#[test]
fn snapshot_opens_follow_a_symlinked_parent_but_not_a_symlinked_store() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    drop(cipher.open(&fixture.path(), key.as_slice(), false).unwrap());
    // Every keyed open goes through the canonical directory, not only `open`.
    let parent = fixture.0.join("parent");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let through = parent.join("encrypted.db");
    let raw = cipher
        .api
        .snapshot_connection(&through, "immutable=1")
        .err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
    assert!(cipher.open_snapshot(&through, key.as_slice()).is_ok());
    assert!(cipher.open_main_file(&through, key.as_slice()).is_ok());
    assert!(cipher.open_as(&through, key.as_slice(), true, true).is_ok());
    let store = fixture.0.join("store.db");
    std::os::unix::fs::symlink(fixture.path(), &store).unwrap();
    for opened in [
        cipher.open_snapshot(&store, key.as_slice()),
        cipher.open_main_file(&store, key.as_slice()),
    ] {
        assert_eq!(opened.err().as_deref(), Some("reserved_database_required"));
    }
    let raw = cipher.api.snapshot_connection(&store, "immutable=1").err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
}

#[test]
fn open_snapshot_sees_wal_through_symlinked_parent_and_refuses_symlinked_wal() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    {
        let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
        db.execute("CREATE TABLE snap(v TEXT)", &[]).unwrap();
        db.execute("INSERT INTO snap VALUES('main')", &[]).unwrap();
    }
    // Leave an uncheckpointed write in -wal while opening snapshot via a symlinked parent.
    let writer = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    writer
        .execute("INSERT INTO snap VALUES('wal')", &[])
        .unwrap();
    let parent = fixture.0.join("parent-wal");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let through = parent.join("encrypted.db");
    let snap = cipher.open_snapshot(&through, key.as_slice()).unwrap();
    assert_eq!(
        snap.scalar("SELECT count(*) FROM snap", &[]).unwrap(),
        Cell::Integer(2)
    );
    drop(snap);
    drop(writer);

    // A symlinked -wal must fail closed (journal_snapshot_unavailable), never fall back to immutable=1.
    let wal = fixture.0.join("encrypted.db-wal");
    let _ = fs::remove_file(&wal);
    std::os::unix::fs::symlink(fixture.path(), &wal).unwrap();
    assert_eq!(
        cipher.open_snapshot(&fixture.path(), key.as_slice()).err(),
        Some("journal_snapshot_unavailable".into())
    );
    let _ = fs::remove_file(&wal);
}

#[test]
fn the_storage_probe_passes_through_a_symlinked_parent() {
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    // The probe's wrong- and missing-key opens are raw, so NOFOLLOW would refuse them under a
    // symlinked parent (macOS /var -> /private/var) without the canonical directory.
    let parent = fixture.0.join("parent");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let probe = parent.join("probe");
    for create in [true, false] {
        let report = StorageProbe::exercise(probe.to_str().unwrap(), key.as_slice(), create);
        assert_eq!(report.unwrap()["status"], "SYNTHETIC_STORAGE_PASS");
    }
}

#[test]
fn the_storage_probe_refuses_a_symlinked_store() {
    let fixture = Fixture::new();
    let key = StorageProbe::random_key().unwrap();
    let real = fixture.0.join("probe");
    StorageProbe::exercise(real.to_str().unwrap(), key.as_slice(), true).unwrap();
    // Only the directory is canonical: a linked store file is still refused.
    let linked = fixture.0.join("linked");
    DirBuilder::new().mode(0o700).create(&linked).unwrap();
    let store = linked.join("synthetic-sp03.db");
    std::os::unix::fs::symlink(real.join("synthetic-sp03.db"), store).unwrap();
    let report = StorageProbe::exercise(linked.to_str().unwrap(), key.as_slice(), false);
    assert_eq!(
        report.err().as_deref(),
        Some("existing_fixture_missing_no_reset")
    );
}

// Linux only: on macOS, Security.framework loads Apple's libsqlite3 into every
// process, so a global lookup finds that copy whatever we link.
#[cfg(target_os = "linux")]
#[test]
fn linked_symbols_are_not_exported() {
    // SAFETY: RTLD_DEFAULT lookup of a NUL-terminated name; the result is only compared.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sqlite3_open_v2".as_ptr()) };
    assert!(symbol.is_null());
}

#[test]
fn self_check_names_a_failed_key_or_provider_read() {
    let api = SqlCipher::linked();
    let db = api.connection(Path::new(":memory:"), false).unwrap();
    db.key(&[7u8; 32], true).unwrap();
    let failing = || db.scalar_text("SELECT provider FROM selfcheck_missing_table");
    let provider = || db.scalar_text("PRAGMA cipher_provider");
    let version = || db.scalar_text("PRAGMA cipher_provider_version");
    let unreached = || -> Result<String, String> { panic!("read after a failed step") };
    // Real SQLite error (SQLITE_ERROR, 1) from each provider read.
    assert_eq!(
        StorageProbe::provider_reads(Ok(()), failing, unreached),
        (
            String::new(),
            String::new(),
            Some("selfcheck_provider_sqlite_query_1".into())
        )
    );
    assert_eq!(
        StorageProbe::provider_reads(Ok(()), provider, failing),
        (
            String::new(),
            String::new(),
            Some("selfcheck_provider_version_sqlite_query_1".into())
        )
    );
    // A failed key call stops before any provider read.
    assert_eq!(
        StorageProbe::provider_reads(Err("key_status_21".into()), unreached, unreached),
        (
            String::new(),
            String::new(),
            Some("selfcheck_key_status_21".into())
        )
    );
    let (name, number, error) = StorageProbe::provider_reads(Ok(()), provider, version);
    assert!(!name.is_empty() && !number.is_empty() && error.is_none());
}

#[test]
fn linked_pinned_reports_the_self_check_code() {
    let blocked = |error: Value| json!({"storage_test_eligible": false, "self_check_error": error});
    assert_eq!(
        VerifiedCipher::verdict(&blocked(json!("selfcheck_provider_sqlite_query_1"))),
        Err("selfcheck_provider_sqlite_query_1".into())
    );
    assert_eq!(
        VerifiedCipher::verdict(&blocked(Value::Null)),
        Err("sqlcipher_build_not_verified".into())
    );
    let manifest = StorageProbe::inspect_linked().unwrap();
    assert_eq!(manifest["self_check_error"], Value::Null);
    assert_eq!(VerifiedCipher::verdict(&manifest), Ok(()));
}
