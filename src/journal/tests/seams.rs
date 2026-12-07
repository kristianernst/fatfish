use super::*;
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::ManualClock;
use crate::runtime::adapter::Candidate;
use crate::runtime::sink::Item;
use std::rc::Rc;

const POLICY: &str = r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"agents-git-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"git"},"text":true},{"id":"agents-note-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"note"},"text":true}]}"#;
/// 2026-10-01T00:00:00Z in Unix nanoseconds.
const OCT_1: u64 = 1_790_812_800_000_000_000;
const HOUR: u64 = 3_600_000_000_000;
const DAY: u64 = 24 * HOUR;

type Runtime = CaptureRuntime<Journal, PolicyAuthority<ManualClock>>;

fn agents() -> WorkspaceId {
    WorkspaceId::parse("agents").unwrap()
}

fn source(feeder: Feeder) -> SourceId {
    let id = match feeder {
        Feeder::Git => "00000000-0000-4000-8000-000000000044",
        Feeder::Note => "00000000-0000-4000-8000-000000000045",
        Feeder::Window => "00000000-0000-4000-8000-000000000046",
        Feeder::Shell => "00000000-0000-4000-8000-000000000047",
        Feeder::Transcript => "00000000-0000-4000-8000-000000000048",
        Feeder::Codex => "00000000-0000-4000-8000-000000000049",
        Feeder::Cursor => "00000000-0000-4000-8000-00000000004a",
    };
    SourceId::parse(id).unwrap()
}

fn runtime(f: &Fixture, wall: &Rc<ManualClock>) -> Runtime {
    let clock = Some(Box::new(wall.clone()) as Box<dyn WallClock>);
    let mut journal =
        Journal::open_clocked(&f.cipher, &f.directory, f.key.as_ref(), true, clock, None).unwrap();
    for feeder in [Feeder::Git, Feeder::Note] {
        let approved = json!({"source_id": source(feeder).as_str(), "kind": "agent",
            "identity_method": "agent_feeder", "agent": {"feeder": feeder},
            "approved_label": null, "approved_locator": null});
        journal
            .register_source(&agents(), &source(feeder), &approved)
            .unwrap();
    }
    let mut authority = PolicyAuthority::new(ManualClock::new(1));
    authority.activate_policy(POLICY).unwrap();
    let mut runtime = CaptureRuntime::with_sink(authority, journal);
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    runtime
}

fn ingest(rt: &mut Runtime, feeder: Feeder, id: Option<SubmissionId>, item: Item) -> bool {
    let identity = SourceIdentity::Agent { feeder };
    let candidate = || Ok(Candidate::agent_text(identity.clone(), "seamcanary", item));
    let outcome = match rt.capture_authorized_as(&source(feeder), &identity, id, candidate) {
        CaptureOutcome::Accepted(id) => rt.complete_accepted(&id),
        other => other,
    };
    matches!(outcome, CaptureOutcome::Submitted(_))
}

#[test]
fn injected_wall_clock_stamps_reads_and_expires() {
    let f = Fixture::new();
    let wall = Rc::new(ManualClock::new(OCT_1));
    let mut rt = runtime(&f, &wall);
    assert!(ingest(&mut rt, Feeder::Git, None, Item::default()));
    let rows = rt.sink().timeline(&agents(), 10).unwrap();
    assert_eq!(
        rows[0].envelope["time"]["wall_start"],
        "2026-10-01T00:00:00.000000000Z"
    );
    // Text is kept 30 days from capture by the injected clock, not the system's.
    wall.advance(29 * DAY);
    assert_eq!(
        rt.sink().search(&agents(), "seamcanary", 10).unwrap().len(),
        1
    );
    wall.advance(2 * DAY);
    assert!(rt.sink().timeline(&agents(), 10).unwrap().is_empty());
    assert!(ingest(&mut rt, Feeder::Note, None, Item::default()));
    assert_eq!(count(rt.sink(), "observations"), 1);
}

#[test]
fn ref_submission_id_known_answer() {
    // Fixed key and inputs; the expected id was computed once from the implementation
    // (and matches an independent HMAC-SHA256 over the same subkey and parts).
    let mut f = Fixture::new();
    f.key = Zeroizing::new([0x42; 32]);
    let journal = f.create();
    assert_eq!(
        journal
            .ref_submission_id(Feeder::Git, "refcanary7")
            .as_str(),
        "9b4208e2-3997-86ff-b641-e8ed259d4b06"
    );
}

#[test]
fn a_ref_dedupes_and_its_item_is_display_only() {
    let f = Fixture::new();
    let mut rt = runtime(&f, &Rc::new(ManualClock::new(OCT_1)));
    let id = rt.sink().ref_submission_id(Feeder::Git, "refcanary7");
    assert_eq!(id, rt.sink().ref_submission_id(Feeder::Git, "refcanary7"));
    assert_ne!(id, rt.sink().ref_submission_id(Feeder::Note, "refcanary7"));
    assert_ne!(id, rt.sink().ref_submission_id(Feeder::Git, "refcanary8"));
    assert_eq!(&id.as_str()[14..15], "8");
    // Keyed by its own subkey, never the payload-digest one.
    let mac = |key: &[u8], parts: &[&[u8]]| {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap();
        parts.iter().for_each(|part| mac.update(part));
        mac.finalize().into_bytes()
    };
    let subkey = mac(f.key.as_ref(), &[b"fatfish/agents/submission/v1"]);
    let tag = mac(
        &subkey,
        &[
            &3u64.to_be_bytes(),
            b"git",
            &10u64.to_be_bytes(),
            b"refcanary7",
        ],
    );
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&tag[..16]);
    (uuid[6], uuid[8]) = ((uuid[6] & 0x0f) | 0x80, (uuid[8] & 0x3f) | 0x80);
    let hex: String = uuid.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(id.as_str().replace('-', ""), hex);
    let item = Item::new(Some("refcanary7"), Some("fatfish")).unwrap();
    for _ in 0..2 {
        assert!(ingest(&mut rt, Feeder::Git, Some(id.clone()), item.clone()));
    }
    assert!(ingest(&mut rt, Feeder::Note, None, Item::default()));
    let rows = rt.sink().timeline(&agents(), 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[1].envelope["item"],
        json!({"ref": "refcanary7", "locator": "fatfish"})
    );
    assert!(rows[0].envelope.get("item").is_none());
    assert!(
        rt.sink()
            .search(&agents(), "refcanary7", 10)
            .unwrap()
            .is_empty()
    );
    let observation_id = rows[1].envelope["observation_id"].as_str().unwrap().into();
    let item = Forget::Item {
        workspace: agents(),
        observation_id,
    };
    assert_eq!(rt.sink_mut().forget(&item, || Ok(())), Ok(1));
    let rows = rt.sink().timeline(&agents(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].envelope.get("item").is_none());
}

#[test]
fn item_caps_are_bytes_and_a_locator_is_a_basename() {
    assert!(Item::new(Some(&"a".repeat(200)), Some(&"b".repeat(512))).is_ok());
    assert_eq!(
        Item::new(Some(&"é".repeat(101)), None),
        Err("field_too_long")
    );
    assert_eq!(
        Item::new(None, Some(&"b".repeat(513))),
        Err("field_too_long")
    );
    // A trailing newline too, whatever a schema regex's `$` would allow.
    let controls = [
        "a\n", "a\0b", "a\nb", "a\x1bb", "a\x01b", "a\x7fb", "a\u{85}b", "a\u{9f}b",
    ];
    for reference in [""].iter().chain(&controls) {
        assert_eq!(Item::new(Some(reference), None), Err("field_invalid"));
    }
    for locator in ["", ".", "..", "example/fatfish", "a\\b"]
        .iter()
        .chain(&controls)
    {
        assert_eq!(Item::new(None, Some(locator)), Err("field_invalid"));
    }
    for fine in ["...", ".fatfish", "a b", "fatfish\u{a0}"] {
        assert!(Item::new(Some(fine), Some(fine)).is_ok());
    }
    let mut envelope: Value =
        serde_json::from_str(include_str!("../../../examples/m12/observation-agent.json")).unwrap();
    for (item, valid) in [
        (json!({"ref": "a", "locator": "fatfish"}), true),
        (json!({"ref": "a", "locator": "example/fatfish"}), false),
        (json!({"ref": "a", "locator": ".."}), false),
        (json!({"ref": "a", "locator": "."}), false),
        (json!({"ref": "a", "locator": "..."}), true),
        (json!({"ref": "a", "locator": "a\u{85}b"}), false),
        (json!({"ref": "a\nb", "locator": "fatfish"}), false),
        (json!({"ref": "a\n", "locator": "fatfish"}), false),
        (json!({"ref": "a", "locator": "fatfish\n"}), false),
        (json!({"ref": "a\u{7f}b"}), false),
        (json!({"ref": "a\u{a0}b"}), true),
        (json!({"ref": "a", "agent": "ryan"}), false),
        (json!({}), false),
    ] {
        envelope["item"] = item;
        assert_eq!(schema::validate_envelope(&envelope).is_ok(), valid);
    }
}

#[test]
fn recent_and_search_filter_by_since_and_feeder() {
    let f = Fixture::new();
    let wall = Rc::new(ManualClock::new(OCT_1));
    let mut rt = runtime(&f, &wall);
    for feeder in [Feeder::Git, Feeder::Note, Feeder::Git] {
        assert!(ingest(&mut rt, feeder, None, Item::default()));
        wall.advance(HOUR);
    }
    let read = |since: Option<&str>, feeders: &[Feeder]| {
        let filter = Filter {
            since: since.map(str::to_owned),
            feeders: feeders.to_vec(),
        };
        let journal = rt.sink();
        let recent = journal.recent(&agents(), &filter, 10).unwrap().len();
        let found = journal.search_filtered(&agents(), "seamcanary", &filter, 10);
        assert_eq!(found.unwrap().len(), recent);
        recent
    };
    assert_eq!(read(None, &[]), 3);
    assert_eq!(read(None, &[Feeder::Git]), 2);
    assert_eq!(read(None, &[Feeder::Note]), 1);
    assert_eq!(read(None, &[Feeder::Git, Feeder::Note]), 3);
    assert_eq!(read(Some("2026-10-01T01:00:00Z"), &[]), 2);
    assert_eq!(read(Some("2026-10-01T03:00:00+02:00"), &[Feeder::Git]), 1);
}

#[test]
fn snippet_cuts_on_a_utf8_boundary_with_ascii_dots() {
    assert_eq!(snippet("short", 40), "short");
    assert_eq!(snippet("abcdefgh", 6), "abc...");
    assert_eq!(snippet("aéééé", 5), "a...");
    assert_eq!(snippet("aéééé", 6), "aé...");
    for max in 0..=3 {
        assert_eq!(snippet("abcdefgh", max), ".".repeat(max));
    }
}
