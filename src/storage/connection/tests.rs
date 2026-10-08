use super::*;
use std::collections::BTreeSet;
use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/sqlcipher-test");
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

fn manifest() -> Value {
    let path = std::env::var_os("FATFISH_SQLCIPHER_TEST_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/sqlcipher-test/manifest.json")
        });
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn commoncrypto_rejects_a_different_or_missing_os_build() {
    let (library, mut pin) = VerifiedCipher::test_pin(&manifest()).unwrap();
    let platform = format!("macos/{}", std::env::consts::ARCH);
    for os_build in [json!("different-build"), Value::Null] {
        pin["artifacts"][&platform]["os_build"] = os_build;
        assert!(
            matches!(VerifiedCipher::load_pinned(Path::new(&library), &pin),
            Err(reason) if reason == "sqlcipher_build_not_verified")
        );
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
    let unkeyed = cipher.api.connection(&path, true).unwrap();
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

#[test]
fn atomic_replacement_cannot_run_unverified_constructors() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let fixture = Fixture::new();
    let (source, _) = VerifiedCipher::test_pin(&manifest()).unwrap();
    let original = fixture.0.join("installation");
    let replacement = fixture.0.join("replacement");
    fs::copy(source, &original).unwrap();
    let mut compiler = Command::new("cc");
    if cfg!(target_os = "macos") {
        compiler.arg("-dynamiclib");
    } else {
        compiler.args(["-shared", "-fPIC"]);
    }
    let mut compiler = compiler
        .args(["-x", "c", "-", "-o"])
        .arg(&replacement)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    compiler.stdin.take().unwrap().write_all(
        b"#include <stdlib.h>\n__attribute__((constructor)) static void init(void) { _Exit(93); }\n"
    ).unwrap();
    assert!(compiler.wait_with_output().unwrap().status.success());

    for (mode, expected) in [("control", 93), ("pin_rejection", 0), ("replacement", 0)] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::connection::tests::library_replacement_child",
                "--nocapture",
            ])
            .env("FATFISH_LIBRARY_REPLACEMENT_MODE", mode)
            .env("FATFISH_LIBRARY_REPLACEMENT_DIRECTORY", &fixture.0)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "library replacement mode: {mode}"
        );
    }
}

#[test]
fn library_replacement_child() {
    let Ok(mode) = std::env::var("FATFISH_LIBRARY_REPLACEMENT_MODE") else {
        return;
    };
    let directory =
        PathBuf::from(std::env::var_os("FATFISH_LIBRARY_REPLACEMENT_DIRECTORY").unwrap());
    let original = directory.join("installation");
    let replacement = directory.join("replacement");
    if mode == "control" {
        let _ = Library::open(&replacement, None);
        panic!("replacement constructor did not run");
    }
    let (_, pin) = VerifiedCipher::test_pin(&manifest()).unwrap();
    if mode == "pin_rejection" {
        assert!(
            matches!(VerifiedCipher::load_pinned(&replacement, &pin), Err(reason) if reason == "sqlcipher_build_not_verified")
        );
        return;
    }
    let artifact = LibraryArtifact::snapshot(&original).unwrap().unwrap();
    let digest = artifact.digest.clone();
    let snapshot = artifact.directory.0.clone();
    assert!(
        fs::metadata(artifact.directory.path())
            .unwrap()
            .permissions()
            .readonly()
    );
    assert_eq!(
        fs::metadata(&snapshot).unwrap().permissions().mode() & 0o777,
        0o500
    );
    fs::rename(&replacement, &original).unwrap();
    let cipher = VerifiedCipher::load_artifact(artifact, &pin).unwrap();
    fs::remove_file(&original).unwrap();
    let report = StorageProbe::inspect_loaded(&cipher.api, &pin).unwrap();
    assert_eq!(report["artifact_sha256"], digest);
    assert_eq!(report["storage_test_eligible"], true);
    let db = cipher.api.connection(Path::new(":memory:"), false).unwrap();
    drop(cipher);
    assert!(snapshot.exists());
    assert_eq!(db.scalar("SELECT 1", &[]).unwrap(), Cell::Integer(1));
    drop(db);
    assert!(!snapshot.exists());
}

#[test]
fn library_snapshots_are_bounded_and_removed_on_pin_failure() {
    let (source, mut pin) = VerifiedCipher::test_pin(&manifest()).unwrap();
    let artifact = LibraryArtifact::snapshot(Path::new(&source))
        .unwrap()
        .unwrap();
    let directory = artifact.directory.0.clone();
    let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
    pin["artifacts"][&platform]["sha256"] = json!("mismatch");
    assert!(VerifiedCipher::load_artifact(artifact, &pin).is_err());
    assert!(!directory.exists());

    let fixture = Fixture::new();
    let oversized = fixture.0.join("oversized-library");
    fs::File::create(&oversized)
        .unwrap()
        .set_len(MAX_LIBRARY_BYTES + 1)
        .unwrap();
    assert!(
        matches!(LibraryArtifact::snapshot(&oversized), Err(reason) if reason == "library_size_limit")
    );
}

#[test]
fn linked_self_check_matches_pin() {
    let pin: Value = serde_json::from_str(BUILD).unwrap();
    let report = StorageProbe::inspect_linked().unwrap();
    assert_eq!(report["backend"], "linked");
    assert_eq!(report["build_pinned"], true);
    assert_eq!(report["storage_test_eligible"], true);
    assert_eq!(report["artifact_sha256"], Value::Null);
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

// Linux only: on macOS, Security.framework loads Apple's libsqlite3 into every
// process, so a global lookup finds that copy whatever we link.
#[cfg(target_os = "linux")]
#[test]
fn linked_symbols_are_not_exported() {
    // SAFETY: RTLD_DEFAULT lookup of a NUL-terminated name; the result is only compared.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sqlite3_open_v2".as_ptr()) };
    assert!(symbol.is_null());
}
