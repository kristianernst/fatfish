//! M1.2 contract seams: representation identity, capture class, digest scheme,
//! per-representation clocks, and local custodian id.

use serde_json::Value;
use std::io::Write;
use std::process::{Command, Output, Stdio};

const JOURNAL_SQL: &str = include_str!("../contracts/001_journal.sql");
const OBSERVATION_SCHEMA: &str = include_str!("../contracts/observation.schema.json");
const HANDOFF: &str = include_str!("../contracts/journal-handoff.md");

const ZERO32: &str = "X'0000000000000000000000000000000000000000000000000000000000000000'";
const ONE32: &str = "X'0000000000000000000000000000000000000000000000000000000000000001'";

fn sqlite(sql: &str) -> Output {
    let mut child = Command::new("sqlite3")
        .args(["-batch", "-bail", ":memory:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sqlite3");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(sql.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn apply(body: &str) -> Output {
    sqlite(&format!("{JOURNAL_SQL};\n{body}"))
}

fn ok(body: &str) -> String {
    let out = apply(body);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn fails(body: &str) {
    assert!(!apply(body).status.success());
}

fn envelope(class: &str, workspace: &str) -> String {
    format!(
        r#"{{"observation_id":"o1","workspace_id":"{workspace}","device_id":"d1","device_sequence":"1","boot_id":"b1","adapter":{{"submission_id":"sub1"}},"source":{{"source_id":"s1"}},"authorization":{{"class":"{class}","policy_epoch":"4","source_epoch":"7","session_epoch":"2"}},"time":{{"clock_domain_id":"b1"}}}}"#
    )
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
  '{env}');
"
    )
}

fn seed() -> String {
    format!(
        "
{}
INSERT INTO payloads VALUES('p-text','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z');
INSERT INTO payloads VALUES('p-image','personal','image','window-png/1','image/png',1,{ONE32},X'69',1,'2026-09-11T08:15:00Z');
",
        observe(1, &envelope("capture", "personal"))
    )
}

fn link(representation: &str, modality: &str, payload: &str, start: i64, end: i64) -> String {
    format!(
        "INSERT INTO observation_payloads VALUES('o1','personal','{representation}','{modality}','{payload}','2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.140Z',{start},{end},'b1','2026-10-11T08:15:00Z');\n"
    )
}

#[test]
fn envelope_requires_capture_class_only() {
    let schema: Value = serde_json::from_str(OBSERVATION_SCHEMA).unwrap();
    let auth = &schema["properties"]["authorization"];
    assert_eq!(auth["properties"]["class"]["const"], "capture");
    let required = auth["required"].as_array().unwrap();
    assert!(required.iter().any(|v| v == "class"));
    for example in [
        include_str!("../examples/observation-text.json"),
        include_str!("../examples/observation-image.json"),
        include_str!("../examples/observation-paired.json"),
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
        serde_json::from_str(include_str!("../examples/observation-paired.json")).unwrap();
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
INSERT INTO payloads VALUES('p1','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z');
INSERT INTO payloads VALUES('p2','personal','text','native-ax/1','approved-text-json',2,{ZERO32},X'74',1,'2026-09-11T08:15:00Z');
"
    ));
    fails(&format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO payloads VALUES('p1','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z');
INSERT INTO payloads VALUES('p2','personal','text','native-ax/1','approved-text-json',1,{ZERO32},X'75',1,'2026-09-11T08:15:00Z');
"
    ));

    fails(&format!(
        "
INSERT INTO workspaces VALUES('personal','personal','local-custodian-01');
INSERT INTO workspaces VALUES('other','other','local-custodian-02');
INSERT INTO sources VALUES('s1','personal','native','{{}}');
INSERT INTO payloads VALUES('p-text','other','text','native-ax/1','approved-text-json',1,{ZERO32},X'74',1,'2026-09-11T08:15:00Z');
INSERT INTO observations VALUES(
  'o1','personal','s1','d1',1,'b1','sub1',4,7,2,
  '2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.180Z',1000000000,1080000000,'b1',
  '{env}');
INSERT INTO observation_payloads VALUES('o1','personal','r-text','text','p-text','2026-09-11T08:15:00.100Z','2026-09-11T08:15:00.140Z',1000000000,1040000000,'b1','2026-10-11T08:15:00Z');
",
        env = envelope("capture", "personal").replace('\'', "''")
    ));

    fails(&observe(1, &envelope("publish", "personal")));
    fails(&observe(1, &envelope("capture", "other")));
}

#[test]
fn envelope_agreement_rejects_missing_null_and_lossy_counters() {
    fails(&observe(1, "{}"));
    fails(&observe(
        1,
        r#"{"observation_id":"o1","workspace_id":"personal","device_id":"d1","device_sequence":"1","boot_id":"b1","adapter":{"submission_id":"sub1"},"source":{"source_id":"s1"},"authorization":{"policy_epoch":"4","source_epoch":"7","session_epoch":"2"},"time":{"clock_domain_id":"b1"}}"#,
    ));
    fails(&observe(
        1,
        r#"{"observation_id":"o1","workspace_id":"personal","device_id":"d1","device_sequence":"1","boot_id":"b1","adapter":{"submission_id":"sub1"},"source":{"source_id":"s1"},"authorization":{"class":null,"policy_epoch":"4","source_epoch":"7","session_epoch":"2"},"time":{"clock_domain_id":"b1"}}"#,
    ));
    fails(&observe(
        1,
        r#"{"observation_id":"o1","workspace_id":"personal","device_id":"d1","device_sequence":1,"boot_id":"b1","adapter":{"submission_id":"sub1"},"source":{"source_id":"s1"},"authorization":{"class":"capture","policy_epoch":"4","source_epoch":"7","session_epoch":"2"},"time":{"clock_domain_id":"b1"}}"#,
    ));
    fails(&observe(
        1,
        r#"{"observation_id":"o1","workspace_id":"personal","device_id":"d1","device_sequence":"1abc","boot_id":"b1","adapter":{"submission_id":"sub1"},"source":{"source_id":"s1"},"authorization":{"class":"capture","policy_epoch":"4","source_epoch":"7","session_epoch":"2"},"time":{"clock_domain_id":"b1"}}"#,
    ));
    fails(&observe(
        9223372036854775807,
        r#"{"observation_id":"o1","workspace_id":"personal","device_id":"d1","device_sequence":"9223372036854775808","boot_id":"b1","adapter":{"submission_id":"sub1"},"source":{"source_id":"s1"},"authorization":{"class":"capture","policy_epoch":"4","source_epoch":"7","session_epoch":"2"},"time":{"clock_domain_id":"b1"}}"#,
    ));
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
