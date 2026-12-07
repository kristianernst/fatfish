//! M1.2 contract seams: representation identity, capture class, digest scheme,
//! per-representation clocks, and local custodian id.

use linked::sqlite;
use serde_json::Value;
use sha2::{Digest, Sha256};

const JOURNAL_SQL: &str = include_str!("../../contracts/m12/001_journal.sql");
const OBSERVATION_SCHEMA: &str = include_str!("../../contracts/m12/observation.schema.json");
const HANDOFF: &str = include_str!("../../contracts/journal-handoff.md");

/// Original handoff hashes. Do not update these to match live `m12/` copies.
const FROZEN_HANDOFF: &[(&str, &str)] = &[
    (
        "contracts/001_journal.sql",
        "25ce9a1bb662e490e453b8541a28a5f143b8918341066c1f67455ed76f38e78e",
    ),
    (
        "contracts/README.md",
        "6b7cee135dd1505744f6036b3bc75361af91e016fa96bbb90712423fccdbc1e9",
    ),
    (
        "contracts/observation.schema.json",
        "7160cdc5ecd6a35558c2cd50d251bb8ff887601c9d4e9075913175000875a58a",
    ),
    (
        "examples/observation-image.json",
        "025aba1d5b8c3dba0035384684db74a0c342b19a9844d3a278e4e6bc7416c86c",
    ),
    (
        "examples/observation-paired.json",
        "74709285eb7e9857b9e98558f7bed5049ef926e5475ede7aa4e9cbb47d8288b2",
    ),
    (
        "examples/observation-text.json",
        "f145b236b94463c01fdfa4fe434bf42f8cb8d2836b27d2ffd19daef46a23f3e0",
    ),
];

const ZERO32: &str = "X'0000000000000000000000000000000000000000000000000000000000000000'";
const ONE32: &str = "X'0000000000000000000000000000000000000000000000000000000000000001'";

/// The only unsafe code in this file: the C API of the SQLCipher linked into the crate.
mod linked {
    use fatfish_spikes as _; // links the vendored SQLCipher (build.rs) these symbols come from
    use std::ffi::{CStr, CString, c_char, c_int, c_void};

    type Row =
        unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;

    // SAFETY: signatures match sqlite3.h of the SQLCipher that build.rs links into the crate.
    unsafe extern "C" {
        fn sqlite3_open_v2(
            f: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            row: Option<Row>,
            arg: *mut c_void,
            err: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
        fn sqlite3_close(db: *mut c_void) -> c_int;
    }

    /// Keeps the last row, as the `sqlite3` shell's list mode prints it (`|`, NULL as empty).
    unsafe extern "C" fn last_row(
        out: *mut c_void,
        n: c_int,
        values: *mut *mut c_char,
        _: *mut *mut c_char,
    ) -> c_int {
        // SAFETY: `out` is the `String` that `sqlite` passes to sqlite3_exec, and
        // `values` holds `n` nullable NUL-terminated strings for this call.
        unsafe {
            let out = &mut *out.cast::<String>();
            out.clear();
            for i in 0..n as usize {
                if i > 0 {
                    out.push('|');
                }
                let value = *values.add(i);
                if !value.is_null() {
                    out.push_str(&CStr::from_ptr(value).to_string_lossy());
                }
            }
        }
        0
    }

    /// Runs `sql` on a fresh in-memory database of the linked SQLCipher (FTS5 built
    /// in) and stops at the first error, like `sqlite3 -batch -bail :memory:`.
    pub(super) fn sqlite(sql: &str) -> Result<String, String> {
        const SQLITE_OPEN_READWRITE_CREATE: c_int = 0x2 | 0x4;
        let sql = CString::new(sql).unwrap();
        let mut db = std::ptr::null_mut();
        let mut last = String::new();
        // SAFETY: the strings outlive each call, `last` outlives sqlite3_exec, and
        // `db` is closed exactly once on every path, after its last use (a failed
        // open still allocates a handle; sqlite3_close(NULL) is a no-op).
        unsafe {
            let open = sqlite3_open_v2(
                c":memory:".as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE_CREATE,
                std::ptr::null(),
            );
            if open != 0 {
                let error = CStr::from_ptr(sqlite3_errmsg(db))
                    .to_string_lossy()
                    .into_owned();
                sqlite3_close(db);
                panic!("open :memory: failed ({open}): {error}");
            }
            let status = sqlite3_exec(
                db,
                sql.as_ptr(),
                Some(last_row),
                (&raw mut last).cast(),
                std::ptr::null_mut(),
            );
            let result = match status {
                0 => Ok(last),
                _ => Err(CStr::from_ptr(sqlite3_errmsg(db))
                    .to_string_lossy()
                    .into_owned()),
            };
            assert_eq!(sqlite3_close(db), 0, "close :memory:");
            result
        }
    }
}

fn apply(body: &str) -> Result<String, String> {
    sqlite(&format!("{JOURNAL_SQL};\n{body}"))
}

#[track_caller]
fn ok(body: &str) -> String {
    apply(body).unwrap().trim().to_owned()
}

#[track_caller]
fn fails(body: &str) {
    assert!(apply(body).is_err());
}

fn compact_envelope() -> &'static str {
    r#"{"adapter":{},"source":{},"authorization":{}}"#
}

fn observe(seq: i64, env: &str) -> String {
    let env = env.replace('\'', "''");
    format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO sources VALUES('s1','personal','native','{{}}');
INSERT INTO observations VALUES(
  'o1','personal','s1','d1',{seq},'b1','sub1',4,7,2,
  '2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.180Z',1000000000,1080000000,'b1',
  '{env}',NULL,NULL,'2026-10-11T08:15:00Z');
"
    )
}

fn seed() -> String {
    format!(
        "
{}
INSERT INTO payloads VALUES('p-text','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z',NULL);
INSERT INTO payloads VALUES('p-image','personal','image','window-png/1','image/png',1,{ONE32},X'69',1,'2026-09-11T08:15:00Z',NULL);
",
        observe(1, compact_envelope())
    )
}

fn link(representation: &str, modality: &str, payload: &str, start: i64, end: i64) -> String {
    format!(
        "INSERT INTO observation_payloads VALUES('o1','personal','{representation}','{modality}','{payload}','2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.140Z',{start},{end},'b1','2026-10-11T08:15:00Z');\n"
    )
}

#[test]
fn contract_runs_on_linked_sqlcipher_with_fts5() {
    let version = sqlite("PRAGMA cipher_version;").unwrap();
    assert!(
        !version.trim().is_empty(),
        "not SQLCipher: PRAGMA cipher_version returned no row"
    );
    let hit = sqlite(
        "CREATE VIRTUAL TABLE t USING fts5(x);
INSERT INTO t VALUES('synthetic journal text');
SELECT x FROM t WHERE t MATCH 'journal';",
    )
    .expect("FTS5 missing from the linked SQLCipher");
    assert_eq!(hit, "synthetic journal text");
    // Same strings as the self-check pin (native/sqlcipher-build.json linked.crypto).
    // SQLCipher reports the provider only once a key has created a codec context.
    let provider = sqlite("PRAGMA key = 'journal-contract'; PRAGMA cipher_provider;").unwrap();
    let expected = if cfg!(target_os = "macos") {
        "commoncrypto"
    } else {
        "openssl"
    };
    assert_eq!(provider, expected, "PRAGMA cipher_provider");
}

#[test]
fn live_observation_schema_id_is_distinct_from_frozen() {
    let live: Value = serde_json::from_str(OBSERVATION_SCHEMA).unwrap();
    let frozen: Value =
        serde_json::from_str(include_str!("../../contracts/observation.schema.json")).unwrap();
    assert_eq!(live["$id"], "urn:fatfish:m12:observation:1");
    assert_eq!(frozen["$id"], "urn:fatfish:m1:observation:1");
    assert_ne!(live["$id"], frozen["$id"]);
}

#[test]
fn envelope_requires_capture_class_only() {
    let schema: Value = serde_json::from_str(OBSERVATION_SCHEMA).unwrap();
    let auth = &schema["properties"]["authorization"];
    assert_eq!(auth["properties"]["class"]["const"], "capture");
    let required = auth["required"].as_array().unwrap();
    assert!(required.iter().any(|v| v == "class"));
    for example in [
        include_str!("../../examples/m12/observation-text.json"),
        include_str!("../../examples/m12/observation-image.json"),
        include_str!("../../examples/m12/observation-paired.json"),
    ] {
        let value: Value = serde_json::from_str(example).unwrap();
        assert_eq!(value["authorization"]["class"], "capture");
    }
}

#[test]
fn representation_id_is_identity_and_modality_uniqueness_is_removable() {
    assert!(JOURNAL_SQL.contains("PRIMARY KEY(observation_id, representation_id)"));
    assert!(JOURNAL_SQL.contains("CREATE UNIQUE INDEX observation_payloads_m1_one_per_modality"));
    assert!(!JOURNAL_SQL.contains("PRIMARY KEY(observation_id,modality)"));

    let paired: Value =
        serde_json::from_str(include_str!("../../examples/m12/observation-paired.json")).unwrap();
    let reps = paired["representations"].as_array().unwrap();
    assert_ne!(reps[0]["representation_id"], reps[1]["representation_id"]);
    assert_ne!(reps[0]["time"], paired["time"]);
    assert_ne!(reps[1]["time"], paired["time"]);
    assert_ne!(reps[0]["time"], reps[1]["time"]);

    ok(&format!(
        "{}{}{}",
        seed(),
        link("r-text", "text", "p-text", 1_000_000_000, 1_040_000_000),
        link("r-image", "image", "p-image", 1_040_000_000, 1_080_000_000)
    ));
    fails(&format!(
        "{}{}{}",
        seed(),
        link("r-text", "text", "p-text", 1_000_000_000, 1_040_000_000),
        link("r-text-2", "text", "p-text", 1_000_000_000, 1_040_000_000)
    ));
    ok(&format!(
        "{}{}DROP INDEX observation_payloads_m1_one_per_modality;{}",
        seed(),
        link("r-text", "text", "p-text", 1_000_000_000, 1_040_000_000),
        link("r-text-2", "text", "p-text", 1_000_000_000, 1_040_000_000)
    ));
    fails(&format!(
        "{}{}{}",
        seed(),
        link("r-dup", "text", "p-text", 1_000_000_000, 1_040_000_000),
        link("r-dup", "image", "p-image", 1_040_000_000, 1_080_000_000)
    ));
}

#[test]
fn custodian_digest_scheme_composite_fks_and_envelope_agreement() {
    fails("INSERT INTO workspaces VALUES('personal','personal');");
    fails(&format!(
        "{}INSERT INTO workspaces VALUES('work','work','short');",
        seed()
    ));

    let version = ok("SELECT value FROM schema_meta WHERE key='digest_scheme_version';");
    assert_eq!(version, "1");

    ok(&format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO payloads VALUES('p1','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z',NULL);
INSERT INTO payloads VALUES('p2','personal','text','native-ax/1','approved-text-json',2,{ZERO32},X'74',1,'2026-09-11T08:15:00Z',NULL);
"
    ));
    fails(&format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO payloads VALUES('p1','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z',NULL);
INSERT INTO payloads VALUES('p2','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'75',1,'2026-09-11T08:15:00Z',NULL);
"
    ));

    fails(&format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO workspaces VALUES('other','other','local-custodian-02');
INSERT INTO sources VALUES('s1','personal','native','{{}}');
INSERT INTO payloads VALUES('p-text','other','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z',NULL);
INSERT INTO observations VALUES(
  'o1','personal','s1','d1',1,'b1','sub1',4,7,2,
  '2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.180Z',1000000000,1080000000,'b1',
  '{env}',NULL,NULL,'2026-10-11T08:15:00Z');
INSERT INTO observation_payloads VALUES('o1','personal','r-text','text','p-text','2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.140Z',1000000000,1040000000,'b1','2026-10-11T08:15:00Z');
",
        env = compact_envelope()
    ));

    // Format 6: column-owned fields are refused in envelope_json so the two can never disagree.
    fails(&observe(1, r#"{"authorization":{"class":"publish"}}"#));
    fails(&observe(1, r#"{"workspace_id":"other"}"#));
}

#[test]
fn format_6_compact_checks_webp_dhash_embeddings_and_sessions() {
    // Redundant column-owned fields are rejected in stored envelope_json.
    for redundant in [
        r#"{"observation_id":"o1"}"#,
        r#"{"workspace_id":"personal"}"#,
        r#"{"device_id":"d1"}"#,
        r#"{"device_sequence":"1"}"#,
        r#"{"boot_id":"b1"}"#,
        r#"{"adapter":{"submission_id":"sub1"}}"#,
        r#"{"source":{"source_id":"s1"}}"#,
        r#"{"authorization":{"class":"capture"}}"#,
        r#"{"authorization":{"policy_epoch":"4"}}"#,
        r#"{"authorization":{"source_epoch":"7"}}"#,
        r#"{"authorization":{"session_epoch":"2"}}"#,
        r#"{"time":{"clock_domain_id":"other-boot"}}"#,
        r#"{"source":{"agent":{"feeder":"note"}}}"#,
    ] {
        fails(&observe(1, redundant));
    }
    // Same-clock time block is allowed when columns cannot rebuild it verbatim.
    ok(&observe(1, r#"{"time":{"clock_domain_id":"b1"}}"#));

    // image/webp + 8B and 128B dhash are accepted; invalid dhash lengths or text dhash refused.
    ok(&format!(
        "{}INSERT INTO payloads VALUES('p-webp','personal','image','window-webp/1','image/webp',1,X'0200000000000000000000000000000000000000000000000000000000000000',X'5249',2,'2026-09-11T08:15:00Z',zeroblob(8));
INSERT INTO payloads VALUES('p-webp2','personal','image','window-webp/1','image/webp',1,X'0300000000000000000000000000000000000000000000000000000000000000',X'5249',2,'2026-09-11T08:15:00Z',zeroblob(128));",
        seed()
    ));
    fails(&format!(
        "{}INSERT INTO payloads VALUES('p-bad','personal','image','window-webp/1','image/webp',1,X'0400000000000000000000000000000000000000000000000000000000000000',X'5249',2,'2026-09-11T08:15:00Z',zeroblob(16));",
        seed()
    ));
    fails(&format!(
        "{}INSERT INTO payloads VALUES('p-badt','personal','text','native-ax/1','approved-text-json',1,X'0500000000000000000000000000000000000000000000000000000000000000',X'74',1,'2026-09-11T08:15:00Z',zeroblob(8));",
        seed()
    ));

    // coverage_gaps allows all 7 feeders and rejects unknown ones.
    for feeder in [
        "git",
        "note",
        "window",
        "shell",
        "transcript",
        "codex",
        "cursor",
    ] {
        ok(&format!(
            "INSERT INTO coverage_gaps VALUES('g-{feeder}','d1','2026-09-11T08:15:00Z','2026-09-11T08:15:00Z','adapter_unavailable','all','{feeder}');"
        ));
    }
    fails(
        "INSERT INTO coverage_gaps VALUES('g-bad','d1','2026-09-11T08:15:00Z','2026-09-11T08:15:00Z','adapter_unavailable','all','cron');",
    );

    // WITHOUT ROWID symmetric int8 embedding enforces 260 bytes.
    ok(&format!(
        "{}INSERT INTO embedding VALUES('personal','p-text','embeddinggemma-300m-q4-256',zeroblob(260),'2026-09-11T08:15:00Z');",
        seed()
    ));
    fails(&format!(
        "{}INSERT INTO embedding VALUES('personal','p-text','embeddinggemma-300m-q4-256',zeroblob(1024),'2026-09-11T08:15:00Z');",
        seed()
    ));

    // sessions + session_links + session_frames enforce FKs (ON DELETE CASCADE).
    let remaining = ok(&format!(
        "{}INSERT INTO sessions VALUES('sess-1','personal','slug','committed','walkthrough','o1','2026-09-11T08:15:00Z','2026-09-11T08:15:00Z','2026-09-11T08:15:00Z');
INSERT INTO session_links VALUES('sess-1','o1',NULL,'evidence','cap','2026-09-11T08:15:00Z');
INSERT INTO session_frames VALUES('f-1','sess-1','o1',1,1,1,1,'pinned','cap',X'89504e47','2026-09-11T08:15:00Z');
DELETE FROM observations WHERE observation_id='o1';
SELECT (SELECT count(*) FROM sessions) || ':' || (SELECT count(*) FROM session_links) || ':' || (SELECT count(*) FROM session_frames);",
        seed()
    ));
    assert_eq!(remaining, "0:0:0");
}

#[test]
fn representation_clocks_are_first_class() {
    let cols = ok(
        "SELECT group_concat(name) FROM pragma_table_info('observation_payloads') ORDER BY cid;",
    );
    for col in [
        "representation_id",
        "wall_start_utc",
        "wall_end_utc",
        "monotonic_start_ns",
        "monotonic_end_ns",
        "clock_domain_id",
    ] {
        assert!(cols.split(',').any(|c| c == col), "{cols} missing {col}");
    }
    ok(&format!(
        "{}{}",
        seed(),
        link("r-text", "text", "p-text", 1_000_000_000, 1_040_000_000)
    ));
    fails(&format!(
        "{}INSERT INTO observation_payloads VALUES('o1','personal','r-text','text','p-text','2026-10-11T08:15:00Z');",
        seed()
    ));
}

#[test]
fn handoff_states_the_seams() {
    for needle in [
        "representation_id",
        "authorization.class",
        "digest_scheme_version",
        "fatfish/journal/payload-digest/v{n}",
        "owner_principal_id",
        "Copying `observation.time`",
        "payload-row metadata",
        "not an `observation.schema.json` field",
    ] {
        assert!(HANDOFF.contains(needle), "missing {needle}");
    }
    assert!(
        !HANDOFF.contains("`digest_scheme_version`, and\n`authorization.class`"),
        "digest_scheme_version must not be listed as an envelope field"
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, &b| {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0xf) as usize] as char);
            out
        })
}

#[test]
fn frozen_handoff_checksums_match_protected_contracts() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(root.join("SHA256SUMS.txt")).unwrap();
    let listed: std::collections::HashMap<&str, &str> = manifest
        .lines()
        .map(|line| {
            let (hash, path) = line.split_once("  ").expect(line);
            (path, hash)
        })
        .collect();
    for (path, want) in FROZEN_HANDOFF {
        assert_eq!(
            listed.get(path),
            Some(want),
            "{path} hash rewritten in SHA256SUMS.txt"
        );
        let got = sha256_hex(&std::fs::read(root.join(path)).unwrap());
        assert_eq!(
            got, *want,
            "{path} bytes drifted from the frozen handoff hash"
        );
    }
    for (path, want) in &listed {
        let frozen = (path.starts_with("docs/archive/")
            || path.starts_with("assets/")
            || path.starts_with("contracts/")
            || path.starts_with("examples/"))
            && !path.starts_with("contracts/m12/")
            && !path.starts_with("examples/m12/");
        assert!(frozen, "{path} is live and must not be in SHA256SUMS.txt");
        let got = sha256_hex(&std::fs::read(root.join(path)).unwrap());
        assert_eq!(got, *want, "{path}");
    }
}
