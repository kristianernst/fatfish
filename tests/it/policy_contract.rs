//! A0 contract checks: the vocabulary must line up with the files it claims to
//! agree with, and nothing may be constructible into an authorization.

use fatfish_spikes::policy::admission::{
    DenyReason, MAX_ENCODED_IMAGE_BYTES, MAX_INPUT_PIXELS, MAX_STRUCTURED_TEXT_BYTES,
    MAX_TEXT_UTF8_BYTES,
};
use fatfish_spikes::policy::epoch::{MAX_EPOCH, PolicyEpoch, SourceEpoch};
use fatfish_spikes::policy::identity::{EditorResource, Origin, SourceIdentity};
use fatfish_spikes::policy::ids::{BootId, DeviceId, GrantId, SourceId, SubmissionId, WorkspaceId};

const JOURNAL_SQL: &str = include_str!("../../contracts/m12/001_journal.sql");
const POLICY_EXAMPLE: &str = include_str!("../../examples/policy.example.toml");

const ALL_DENY_REASONS: [DenyReason; 21] = [
    DenyReason::NoActivePolicy,
    DenyReason::CaptureDisabled,
    DenyReason::Paused,
    DenyReason::SessionUnverified,
    DenyReason::PermissionMissing,
    DenyReason::StorageBlocked,
    DenyReason::HardExcluded,
    DenyReason::InvalidIdentity,
    DenyReason::PrivateBrowsing,
    DenyReason::AdapterRouting,
    DenyReason::AmbiguousWorkspace,
    DenyReason::ExplicitDeny,
    DenyReason::NoGrant,
    DenyReason::ModalityNotGranted,
    DenyReason::TooManyGrants,
    DenyReason::SourceRebound,
    DenyReason::SourceChanged,
    DenyReason::EpochChanged,
    DenyReason::TicketExpired,
    DenyReason::LeaseConsumed,
    DenyReason::EpochExhausted,
];

fn browser(origin: &str, path: &str, document: &str) -> SourceIdentity {
    tab(origin, path, document, 7)
}

fn tab(origin: &str, path: &str, document: &str, tab_id: u32) -> SourceIdentity {
    SourceIdentity::Browser {
        profile_id: "fixture-profile".into(),
        tab_id,
        origin: Origin::parse(origin).unwrap(),
        document_id: document.into(),
        path: path.into(),
        private_mode: false,
    }
}

#[test]
fn identifiers_reject_values_their_json_boundary_cannot_carry() {
    assert!(WorkspaceId::parse("personal").is_ok());
    for rejected in ["", "Personal", "-personal", "work space", &"a".repeat(65)] {
        assert!(WorkspaceId::parse(rejected).is_err(), "{rejected:?}");
    }

    assert!(SourceId::parse("00000000-0000-4000-8000-000000000004").is_ok());
    assert!(SubmissionId::parse("00000000-0000-4000-8000-00000000000b").is_ok());
    assert!(DeviceId::parse("00000000-0000-4000-8000-000000000001").is_ok());
    assert!(BootId::parse("00000000-0000-4000-8000-000000000003").is_ok());
    for rejected in [
        "00000000-0000-4000-8000-00000000000",
        "00000000-0000-4000-8000-00000000000G",
        "00000000-0000-4000-8000-00000000000A",
        "personal",
    ] {
        assert!(SourceId::parse(rejected).is_err(), "{rejected:?}");
        assert!(SubmissionId::parse(rejected).is_err(), "{rejected:?}");
        assert!(DeviceId::parse(rejected).is_err(), "{rejected:?}");
        assert!(BootId::parse(rejected).is_err(), "{rejected:?}");
    }

    assert!(GrantId::parse("example-origin-text").is_ok());
    assert!(GrantId::parse(&"a".repeat(81)).is_err());
}

#[test]
fn rejection_codes_never_echo_the_rejected_value() {
    let error = WorkspaceId::parse("Secret Window Title").unwrap_err();
    assert_eq!(error.code(), "invalid_workspace_id");
    assert!(!error.to_string().contains("Secret"));
}

#[test]
fn origin_comparison_is_exact_after_normalization() {
    let trusted = Origin::parse("https://trusted.example").unwrap();
    assert_eq!(
        trusted,
        Origin::parse("https://TRUSTED.example:443").unwrap()
    );
    assert_ne!(trusted, Origin::parse("http://trusted.example").unwrap());
    assert_ne!(
        trusted,
        Origin::parse("https://trusted.example:8443").unwrap()
    );
    assert_ne!(
        trusted,
        Origin::parse("https://trusted.example.evil.test").unwrap()
    );
    assert_ne!(
        trusted,
        Origin::parse("https://sub.trusted.example").unwrap()
    );
    assert_eq!(trusted.to_string(), "https://trusted.example");

    for rejected in [
        "https://trusted.example/atlas",
        "https://user@trusted.example",
        "https://trusted.example:0",
        "ftp://trusted.example",
        "trusted.example",
        "https://",
        "https://.trusted.example",
    ] {
        assert!(Origin::parse(rejected).is_err(), "{rejected:?}");
    }
}

#[test]
fn epochs_increase_and_stop_rather_than_wrap() {
    let first = PolicyEpoch::ZERO.next().unwrap();
    assert!(first > PolicyEpoch::ZERO);
    assert_eq!(first.next().unwrap().get(), 2);

    assert_eq!(SourceEpoch::MAX.get(), MAX_EPOCH);
    assert!(SourceEpoch::MAX.next().is_none(), "exhaustion must block");
    assert_eq!(
        SourceEpoch::MAX.pred().unwrap().next(),
        Some(SourceEpoch::MAX)
    );
    assert!(SourceEpoch::ZERO.pred().is_none());
    assert_eq!(MAX_EPOCH, i64::MAX as u64, "the journal column is signed");
    assert_eq!(
        MAX_EPOCH.to_string().len(),
        19,
        "must fit the schema pattern"
    );
}

#[test]
fn identity_validation_refuses_what_policy_cannot_compare() {
    assert!(
        browser("https://work.example.test", "/atlas", "doc-1")
            .validate()
            .is_ok()
    );
    assert!(
        browser("https://work.example.test", "/atlas?token=x", "doc-1")
            .validate()
            .is_err()
    );
    assert!(
        browser("https://work.example.test", "atlas", "doc-1")
            .validate()
            .is_err()
    );

    assert!(
        SourceIdentity::Editor {
            workspace_root_id: "atlas".into(),
            resource: EditorResource::CanonicalFile("/src/main.rs".into()),
        }
        .validate()
        .is_ok()
    );
    assert!(
        SourceIdentity::Editor {
            workspace_root_id: "atlas".into(),
            resource: EditorResource::Unresolved,
        }
        .validate()
        .is_err(),
        "untitled, remote and virtual resources deny"
    );
    assert!(
        SourceIdentity::Native {
            bundle_id: String::new(),
            process_instance_id: "p1".into(),
            window_token: "w1".into(),
        }
        .validate()
        .is_err()
    );
}

#[test]
fn navigation_changes_the_generation_but_not_the_enrollment() {
    let before = browser("https://work.example.test", "/atlas", "doc-1");
    let navigated = browser("https://work.example.test", "/atlas/report", "doc-2");
    let neighbour = tab("https://work.example.test", "/atlas", "doc-1", 9);
    let other_origin = browser("https://other.example.test", "/atlas", "doc-1");

    for same_source in [&navigated, &neighbour] {
        assert!(before.same_enrollment(same_source));
        assert_ne!(&before, same_source, "a new generation of the same source");
    }
    assert!(!before.same_enrollment(&other_origin));
}

#[test]
fn a_path_cannot_name_something_other_than_it_reads_as() {
    // A grant for /atlas would otherwise cover /atlas/../admin/tokens, and a
    // deny on /admin would not.
    for escape in [
        "/atlas/../admin/tokens",
        "/atlas/%2e%2e/admin/tokens",
        "/atlas/%2E%2E/admin/tokens",
        "/atlas/./admin",
        "/atlas/%2fadmin",
        "/..",
    ] {
        assert!(
            browser("https://work.example.test", escape, "doc-1")
                .validate()
                .is_err(),
            "{escape:?}"
        );
        assert!(
            SourceIdentity::Editor {
                workspace_root_id: "atlas".into(),
                resource: EditorResource::CanonicalFile(escape.into()),
            }
            .validate()
            .is_err(),
            "{escape:?}"
        );
    }

    // A path the envelope would carry is not refused for being multibyte: the
    // schema counts characters, so this must too.
    let danish = format!("/atlas/{}", "æøå".repeat(500));
    assert!(danish.len() > 2048 && danish.chars().count() < 2048);
    assert!(
        browser("https://work.example.test", &danish, "doc-1")
            .validate()
            .is_ok()
    );

    // Dots that are part of a name, not a segment, stay legal.
    for ordinary in ["/atlas/report.v2", "/atlas/..hidden", "/atlas/a..b"] {
        assert!(
            browser("https://work.example.test", ordinary, "doc-1")
                .validate()
                .is_ok(),
            "{ordinary:?}"
        );
    }
}

#[test]
fn no_two_identities_collapse_into_one_comparison() {
    // Delimiter-joined keys would make these two the same source.
    let split_one = SourceIdentity::Native {
        bundle_id: "com.fixture.Notes".into(),
        process_instance_id: "a:b".into(),
        window_token: "c".into(),
    };
    let split_two = SourceIdentity::Native {
        bundle_id: "com.fixture.Notes".into(),
        process_instance_id: "a".into(),
        window_token: "b:c".into(),
    };
    assert!(split_one.same_enrollment(&split_two));
    assert_ne!(split_one, split_two, "distinct windows stay distinct");

    let editor = SourceIdentity::Editor {
        workspace_root_id: "atlas".into(),
        resource: EditorResource::CanonicalFile("/atlas/src/main.rs".into()),
    };
    assert!(!editor.same_enrollment(&split_one), "kinds never match");
}

#[test]
fn every_deny_reason_maps_onto_a_reason_the_journal_accepts() {
    let accepted = journal_gap_reasons();
    assert_eq!(accepted.len(), 11, "coverage_gaps.reason changed");
    for reason in ALL_DENY_REASONS {
        let gap = serde_json::to_value(reason.gap_reason()).unwrap();
        let gap = gap.as_str().unwrap().to_owned();
        assert!(accepted.contains(&gap), "{reason:?} -> {gap}");
    }
}

#[test]
fn stamped_caps_equal_the_safe_policy_example() {
    assert_eq!(MAX_TEXT_UTF8_BYTES as u64, policy_number("max_utf8_bytes"));
    assert_eq!(
        MAX_STRUCTURED_TEXT_BYTES as u64,
        policy_number("max_structured_payload_bytes")
    );
    assert_eq!(MAX_INPUT_PIXELS, policy_number("max_input_pixels"));
    assert_eq!(
        MAX_ENCODED_IMAGE_BYTES as u64,
        policy_number("max_encoded_bytes")
    );
}

fn journal_gap_reasons() -> Vec<String> {
    let (_, rest) = JOURNAL_SQL.split_once("CHECK(reason IN (").unwrap();
    let (list, _) = rest.split_once("))").unwrap();
    list.split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

fn policy_number(key: &str) -> u64 {
    POLICY_EXAMPLE
        .lines()
        .find_map(|line| {
            line.strip_prefix(key)?
                .split_once('=')?
                .1
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or_else(|| panic!("{key} missing from examples/policy.example.toml"))
}
