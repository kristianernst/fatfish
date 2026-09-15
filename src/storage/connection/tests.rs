use super::*;
use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/sqlcipher-test")
            .join(format!(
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

fn manifest() -> Value {
    let path = std::env::var_os("FATFISH_SQLCIPHER_TEST_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/sqlcipher-test/manifest.json")
        });
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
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
    let unkeyed = cipher.api.connection(&path, true).unwrap();
    assert_eq!(
        unkeyed.query("SELECT count(*) FROM sqlite_schema", &[]),
        Err("sqlite_query_26".into())
    );
    drop(unkeyed);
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
        ("cache_size", -2048),
        ("mmap_size", 0),
        ("max_page_count", 2097152),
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
fn test_manifest_is_source_provider_options_and_artifact_bound() {
    let original = manifest();
    let (path, pin) = VerifiedCipher::test_pin(&original).unwrap();
    assert!(VerifiedCipher::load_pinned(Path::new(&path), &pin).is_ok());
    for field in [
        "candidate_version",
        "commit",
        "tarball_sha256",
        "sqlite_source_id",
    ] {
        let mut altered = original.clone();
        altered["source"][field] = json!("mismatch");
        assert!(VerifiedCipher::test_pin(&altered).is_err());
    }
    let mut altered = original.clone();
    altered["required_compile_options"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(VerifiedCipher::test_pin(&altered).is_err());
    let mut altered = original.clone();
    altered["artifact"]["crypto_provider"] = json!("mismatch");
    assert!(VerifiedCipher::test_pin(&altered).is_err());
    for field in ["sha256", "crypto_provider_version"] {
        let mut altered = original.clone();
        altered["artifact"][field] = json!("mismatch");
        let (path, pin) = VerifiedCipher::test_pin(&altered).unwrap();
        assert!(VerifiedCipher::load_pinned(Path::new(&path), &pin).is_err());
    }
    assert!(VerifiedCipher::load(Path::new(&path)).is_err());
    #[cfg(target_os = "macos")]
    assert!(VerifiedCipher::load(Path::new("/usr/lib/libsqlite3.dylib")).is_err());
}
