use super::*;
use crate::storage::host::random_key;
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
    let key = random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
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
    let key = random_key().unwrap();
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
    let key = random_key().unwrap();
    let wrong = random_key().unwrap();
    let path = fixture.path();
    let db = cipher.open(&path, key.as_slice(), false).unwrap();
    db.execute("CREATE TABLE canary(body TEXT)", &[]).unwrap();
    db.execute(
        "INSERT INTO canary VALUES(?1)",
        &[Param::Text("fatfishsynthetickeycanary38b06")],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert!(
        matches!(cipher.open(&path, wrong.as_slice(), false), Err(reason) if reason == "sqlite_query_26")
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(
        matches!(cipher.open(&path, &[], false), Err(reason) if reason == "key_must_be_32_bytes")
    );
    // Connection::open_raw does not canonicalize (a symlinked parent is sqlite_open_14).
    // Same parent rewrite as keyed().
    let unkeyed = Connection::open_raw(&super::canonical_store_path(&path), true).unwrap();
    assert_eq!(
        unkeyed.query("SELECT count(*) FROM sqlite_schema", &[]),
        Err("sqlite_query_26".into())
    );
    drop(unkeyed);
    assert_eq!(fs::read(&path).unwrap(), before);
    let writer = cipher.open(&path, key.as_slice(), false).unwrap();
    assert_eq!(
        writer.scalar("PRAGMA auto_vacuum", &[]).unwrap(),
        Cell::Integer(2)
    );
    drop(writer);
    assert_eq!(fs::read(&path).unwrap(), before);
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
    let key = random_key().unwrap();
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
    let info = StorageProbe::inspect_linked().unwrap();
    assert!(info.build_pinned);
    assert!(info.eligible);
    assert!(info.cipher_version.starts_with("4.19.0"));
    assert_eq!(info.sqlite_version, "3.53.4");
    assert_eq!(info.sqlite_source_id, pin["sqlite_source_id"]);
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
    let info = StorageProbe::inspect_linked().unwrap();
    let features: BTreeSet<&str> = info
        .compile_options
        .iter()
        .map(String::as_str)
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
    let key = random_key().unwrap();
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
    let key = random_key().unwrap();
    drop(cipher.open(&fixture.path(), key.as_slice(), false).unwrap());
    // SQLITE_OPEN_NOFOLLOW refuses a symlink in any component (sqlite_open_14),
    // so `open` goes through the canonical directory (macOS /var -> /private/var).
    let parent = fixture.0.join("parent");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let through = parent.join("encrypted.db");
    let raw = Connection::open_raw(&through, true).err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
    assert!(cipher.open(&through, key.as_slice(), false).is_ok());
    // The store itself as a symlink: refused before SQLite, and by NOFOLLOW below it.
    let store = fixture.0.join("store.db");
    std::os::unix::fs::symlink(fixture.path(), &store).unwrap();
    let opened = cipher.open(&store, key.as_slice(), true).err();
    assert_eq!(opened.as_deref(), Some("reserved_database_required"));
    let raw = Connection::open_raw(&store, true).err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
}

#[test]
fn snapshot_opens_follow_a_symlinked_parent_but_not_a_symlinked_store() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
    drop(cipher.open(&fixture.path(), key.as_slice(), false).unwrap());
    // Every keyed open goes through the canonical directory, not only `open`.
    let parent = fixture.0.join("parent");
    std::os::unix::fs::symlink(&fixture.0, &parent).unwrap();
    let through = parent.join("encrypted.db");
    let raw = Connection::open_snapshot_uri(&through, "immutable=1").err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
    assert!(cipher.open_snapshot(&through, key.as_slice()).is_ok());
    assert!(cipher.open_main_file(&through, key.as_slice()).is_ok());
    assert!(cipher.open(&through, key.as_slice(), true).is_ok());
    let store = fixture.0.join("store.db");
    std::os::unix::fs::symlink(fixture.path(), &store).unwrap();
    for opened in [
        cipher.open_snapshot(&store, key.as_slice()),
        cipher.open_main_file(&store, key.as_slice()),
    ] {
        assert_eq!(opened.err().as_deref(), Some("reserved_database_required"));
    }
    let raw = Connection::open_snapshot_uri(&store, "immutable=1").err();
    assert_eq!(raw.as_deref(), Some("sqlite_open_14"));
}

#[test]
fn open_snapshot_sees_wal_through_symlinked_parent_and_refuses_symlinked_wal() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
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
    let db = Connection::open_raw(Path::new(":memory:"), false).unwrap();
    db.key(&[7u8; 32]).unwrap();
    let failing = || db.scalar_text("SELECT provider FROM selfcheck_missing_table");
    let provider = || db.scalar_text("PRAGMA cipher_provider");
    let unreached = || -> Result<String, String> { panic!("read after a failed step") };
    // Real SQLite error (SQLITE_ERROR, 1) from the provider read.
    assert_eq!(
        StorageProbe::provider_reads(Ok(()), failing),
        (
            String::new(),
            Some("selfcheck_provider_sqlite_query_1".into())
        )
    );
    // A failed key call stops before the provider read.
    assert_eq!(
        StorageProbe::provider_reads(Err("key_status_21".into()), unreached),
        (String::new(), Some("selfcheck_key_status_21".into()))
    );
    let (name, error) = StorageProbe::provider_reads(Ok(()), provider);
    assert!(!name.is_empty() && error.is_none());
}

#[test]
fn linked_pinned_reports_the_self_check_code() {
    let blocked = |self_check_error: Option<&str>| CipherInfo {
        cipher_version: String::new(),
        crypto_provider: String::new(),
        sqlite_version: String::new(),
        sqlite_source_id: String::new(),
        compile_options: Vec::new(),
        build_pinned: false,
        eligible: false,
        self_check_error: self_check_error.map(str::to_owned),
    };
    assert_eq!(
        VerifiedCipher::verdict(&blocked(Some("selfcheck_provider_sqlite_query_1"))),
        Err("selfcheck_provider_sqlite_query_1".into())
    );
    assert_eq!(
        VerifiedCipher::verdict(&blocked(None)),
        Err("sqlcipher_build_not_verified".into())
    );
    let info = StorageProbe::inspect_linked().unwrap();
    assert_eq!(info.self_check_error, None);
    assert_eq!(VerifiedCipher::verdict(&info), Ok(()));
}

#[test]
fn prepared_statement_cache_reuses_handles_and_clears_bindings() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    db.execute("CREATE TABLE items(k INTEGER PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    let (_, hits0, misses0, _, _) = db.stmt_cache_stats();

    let insert = "INSERT INTO items(k, v) VALUES(?1, ?2)";
    let select = "SELECT v FROM items WHERE k=?1";
    for i in 0..10i64 {
        let label = format!("row-{i}");
        db.execute(insert, &[Param::Integer(i), Param::Text(&label)])
            .unwrap();
    }
    db.execute(insert, &[Param::Integer(10), Param::Null])
        .unwrap();

    for i in 0..10i64 {
        assert_eq!(
            db.scalar(select, &[Param::Integer(i)]).unwrap(),
            Cell::Text(format!("row-{i}"))
        );
    }
    assert_eq!(
        db.scalar(select, &[Param::Integer(10)]).unwrap(),
        Cell::Null
    );

    let (len, hits, misses, evictions, _) = db.stmt_cache_stats();
    assert_eq!(len, 2, "only insert + select should be cached");
    assert_eq!(misses - misses0, 2, "each distinct SQL prepared once");
    assert_eq!(
        hits - hits0,
        20,
        "10 repeat inserts + 10 repeat selects must hit cache"
    );
    assert_eq!(evictions, 0);
}

#[test]
fn prepared_statement_cache_evicts_lru_without_leaking_handles() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    db.clear_statement_cache();

    // Fill cache to exact capacity: queries 0..STMT_CACHE_CAP.
    for i in 0..STMT_CACHE_CAP {
        let sql = format!("SELECT {i} + ?1");
        assert_eq!(
            db.scalar(&sql, &[Param::Integer(1)]).unwrap(),
            Cell::Integer(i as i64 + 1)
        );
    }
    let (len, _, _, evictions0, finalized0) = db.stmt_cache_stats();
    assert_eq!(len, STMT_CACHE_CAP);
    assert_eq!(evictions0, 0);

    // Touch query 0 so it moves to MRU; query 1 becomes LRU.
    assert_eq!(
        db.scalar("SELECT 0 + ?1", &[Param::Integer(5)]).unwrap(),
        Cell::Integer(5)
    );
    let (_, hits_before, misses_before, _, _) = db.stmt_cache_stats();

    // Insert 10 more distinct queries to force 10 LRU evictions (evicting 1..=10, keeping 0).
    for i in STMT_CACHE_CAP..(STMT_CACHE_CAP + 10) {
        let sql = format!("SELECT {i} + ?1");
        assert_eq!(
            db.scalar(&sql, &[Param::Integer(0)]).unwrap(),
            Cell::Integer(i as i64)
        );
    }
    let (len, _, _, evictions, finalized) = db.stmt_cache_stats();
    assert_eq!(len, STMT_CACHE_CAP);
    assert_eq!(evictions, 10);
    assert_eq!(finalized - finalized0, 10);

    // Query 0 must still be a cache hit (MRU touch saved it from eviction).
    let (_, hits_mid, misses_mid, _, _) = db.stmt_cache_stats();
    assert_eq!(
        db.scalar("SELECT 0 + ?1", &[Param::Integer(2)]).unwrap(),
        Cell::Integer(2)
    );
    let (_, hits_after_0, misses_after_0, _, _) = db.stmt_cache_stats();
    assert_eq!(hits_after_0, hits_mid + 1);
    assert_eq!(misses_after_0, misses_mid);

    // Query 1 was evicted, so calling it again must miss and re-prepare.
    assert_eq!(
        db.scalar("SELECT 1 + ?1", &[Param::Integer(2)]).unwrap(),
        Cell::Integer(3)
    );
    let (_, _, misses_after_1, evictions_after_1, _) = db.stmt_cache_stats();
    assert_eq!(misses_after_1, misses_after_0 + 1);
    assert_eq!(evictions_after_1, 11);
    assert!(hits_mid >= hits_before && misses_mid >= misses_before);

    // Drop verifies via `sqlite3_next_stmt` that every cached statement is finalized before close.
    drop(db);
}

#[test]
fn prepared_statement_cache_finalizes_cleanly_on_error_panic_and_drop() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
    let db = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    db.execute("CREATE TABLE uniq(k INTEGER PRIMARY KEY)", &[])
        .unwrap();
    db.clear_statement_cache();

    let insert = "INSERT INTO uniq(k) VALUES(?1)";
    db.execute(insert, &[Param::Integer(1)]).unwrap();
    let (len_ok, _, _, _, finalized_before_err) = db.stmt_cache_stats();
    assert_eq!(len_ok, 1);

    // Step error (UNIQUE constraint) on a cached handle: reset + clear_bindings + finalize.
    assert!(db.execute(insert, &[Param::Integer(1)]).is_err());
    let (len_after_err, _, _, _, finalized_after_err) = db.stmt_cache_stats();
    assert_eq!(len_after_err, 0);
    assert_eq!(finalized_after_err, finalized_before_err + 1);

    // Re-populate cache, then trigger parameter_count and parameter_limit errors.
    db.execute(insert, &[Param::Integer(2)]).unwrap();
    assert_eq!(db.execute(insert, &[]), Err("parameter_count".into()));
    assert_eq!(db.stmt_cache_stats().0, 0);

    db.execute(insert, &[Param::Integer(3)]).unwrap();
    let oversized = "x".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        db.execute(insert, &[Param::Text(&oversized)]),
        Err("parameter_limit".into())
    );
    assert_eq!(db.stmt_cache_stats().0, 0);

    // Row-limit error during step must not leave an unfinalized statement behind.
    assert_eq!(
        db.query(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1001) SELECT x FROM n",
            &[],
        ),
        Err("row_limit".into())
    );
    assert_eq!(db.stmt_cache_stats().0, 0);

    // Panic unwind while holding a borrowed cached Statement must reset/clear/finalize cleanly.
    db.execute(insert, &[Param::Integer(4)]).unwrap();
    assert_eq!(db.stmt_cache_stats().0, 1);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _stmt = db.prepare(insert, &[Param::Integer(5)]).unwrap();
        panic!("synthetic unwind with active statement");
    }));
    assert!(unwound.is_err());
    assert_eq!(db.stmt_cache_stats().0, 0);

    // Subsequent queries still work cleanly, clear finalizes every SQLite stmt, and
    // Connection::drop asserts prepared == finalized.
    db.execute(insert, &[Param::Integer(5)]).unwrap();
    assert_eq!(
        db.scalar("SELECT count(*) FROM uniq", &[]).unwrap(),
        Cell::Integer(5)
    );
    assert!(db.has_live_sqlite_stmt());
    db.clear_statement_cache();
    assert!(
        !db.has_live_sqlite_stmt(),
        "every cached sqlite3_stmt must be finalized on clear"
    );
    drop(db);
}

#[test]
fn cached_pragma_data_version_observes_external_writes() {
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let fixture = Fixture::new();
    let key = random_key().unwrap();
    let writer = cipher.open(&fixture.path(), key.as_slice(), false).unwrap();
    writer.execute("CREATE TABLE log(v TEXT)", &[]).unwrap();
    writer
        .execute("INSERT INTO log VALUES('first')", &[])
        .unwrap();

    let reader = cipher.open(&fixture.path(), key.as_slice(), true).unwrap();
    let dv1 = reader.scalar("PRAGMA data_version", &[]).unwrap();
    let dv2 = reader.scalar("PRAGMA data_version", &[]).unwrap();
    assert_eq!(dv1, dv2);

    writer
        .execute("INSERT INTO log VALUES('second')", &[])
        .unwrap();
    let dv3 = reader.scalar("PRAGMA data_version", &[]).unwrap();
    assert_ne!(
        dv3, dv2,
        "cached PRAGMA data_version must observe external write"
    );
    assert_eq!(
        reader.scalar("SELECT count(*) FROM log", &[]).unwrap(),
        Cell::Integer(2)
    );
}
