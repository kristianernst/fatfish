//! Black-box BRA-62 fixtures. Public journal/policy APIs only. No runtime.

use fatfish_spikes::journal::Journal;
use fatfish_spikes::policy::admission::{Decision, DenyReason, Request, Ticket, Want};
use fatfish_spikes::policy::authority::{Permissions, PolicyAuthority};
use fatfish_spikes::policy::clock::ManualClock;
use fatfish_spikes::policy::identity::{Origin, SourceIdentity};
use fatfish_spikes::policy::ids::SourceId;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const SOURCE: &str = "00000000-0000-4000-8000-000000000004";
const MISSING_LIBRARY: &str = "/workspace/no-sqlcipher-bra62-fixtures.so";

fn grant() -> String {
    json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": [{
            "id": "fixture-origin-text",
            "workspace_id": "personal",
            "selector": {"kind": "browser_origin", "origin": "https://work.example.test"},
            "text": true
        }]
    })
    .to_string()
}

fn atlas() -> SourceIdentity {
    SourceIdentity::Browser {
        profile_id: "fixture-profile".into(),
        tab_id: 7,
        origin: Origin::parse("https://work.example.test").unwrap(),
        document_id: "fixture-document-01".into(),
        path: "/atlas".into(),
        private_mode: false,
    }
}

fn source() -> SourceId {
    SourceId::parse(SOURCE).unwrap()
}

fn ready(clock: &ManualClock) -> PolicyAuthority<&ManualClock> {
    let mut authority = PolicyAuthority::new(clock);
    authority.activate_policy(&grant()).unwrap();
    authority.set_permissions(Permissions {
        accessibility: true,
        screen_recording: false,
    });
    authority.verify_session();
    authority.resume().unwrap();
    authority
}

fn admit(authority: &mut PolicyAuthority<&ManualClock>) -> Ticket {
    let identity = atlas();
    match authority.admit(&Request {
        source: &source(),
        identity: &identity,
        want: Want::Text,
    }) {
        Decision::Admit(ticket) => ticket,
        Decision::Deny(reason) => panic!("{reason:?}"),
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let mut bytes = [0u8; 8];
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut bytes)
            .unwrap();
        Self(
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("fatfish-bra62-fx-{:x}", u64::from_le_bytes(bytes))),
        )
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key() -> [u8; 32] {
    let mut key = [0u8; 32];
    File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut key)
        .unwrap();
    key
}

fn test_library() -> Option<PathBuf> {
    let path = std::env::var_os("FATFISH_SQLCIPHER_TEST_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/sqlcipher-test/manifest.json")
        });
    let manifest: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some(PathBuf::from(manifest["artifact"]["path"].as_str()?))
}

#[test]
fn pause_invalidates_outstanding_and_closes_admission() {
    let clock = ManualClock::new(0);
    let mut authority = ready(&clock);
    let ticket = admit(&mut authority);
    let epochs = ticket.epochs();
    assert_eq!(authority.recheck(&source(), epochs), Ok(()));
    authority.pause();
    assert_eq!(
        authority.recheck(&source(), epochs),
        Err(DenyReason::Paused)
    );
    assert_eq!(
        authority.validate(&ticket, &atlas()),
        Err(DenyReason::Paused)
    );
    let identity = atlas();
    assert!(matches!(
        authority.admit(&Request {
            source: &source(),
            identity: &identity,
            want: Want::Text,
        }),
        Decision::Deny(DenyReason::Paused)
    ));
}

#[test]
fn retire_generation_keeps_admission_open() {
    let clock = ManualClock::new(0);
    let mut authority = ready(&clock);
    let ticket = admit(&mut authority);
    let epochs = ticket.epochs();
    authority.retire_generation();
    assert_eq!(
        authority.recheck(&source(), epochs),
        Err(DenyReason::EpochChanged)
    );
    assert_eq!(
        authority.validate(&ticket, &atlas()),
        Err(DenyReason::EpochChanged)
    );
    let fresh = admit(&mut authority);
    assert_eq!(authority.recheck(&source(), fresh.epochs()), Ok(()));
    assert_ne!(fresh.epochs().policy, epochs.policy);
}

#[test]
fn permission_change_revokes_the_generation() {
    let clock = ManualClock::new(0);
    let mut authority = ready(&clock);
    let ticket = admit(&mut authority);
    let epochs = ticket.epochs();
    authority.set_permissions(Permissions::default());
    assert_eq!(
        authority.recheck(&source(), epochs),
        Err(DenyReason::EpochChanged)
    );
    let identity = atlas();
    assert!(matches!(
        authority.admit(&Request {
            source: &source(),
            identity: &identity,
            want: Want::Text,
        }),
        Decision::Admit(_)
    ));
}

#[test]
fn missing_or_unverified_key_never_creates_a_journal() {
    let dir = Temp::new();
    let key = key();
    assert!(Journal::create(Path::new(MISSING_LIBRARY), &dir.0, &key).is_err());
    assert!(!dir.0.exists());
    assert!(Journal::create(Path::new(MISSING_LIBRARY), &dir.0, &[]).is_err());
    assert!(!dir.0.exists());
    assert!(Journal::open(Path::new(MISSING_LIBRARY), &dir.0, &key).is_err());
    assert!(!dir.0.exists());

    fs::create_dir_all(&dir.0).unwrap();
    let planted = dir.0.join("journal.db");
    fs::write(&planted, b"SQLite format 3\0bra62fixturecanary").unwrap();
    let before = fs::read(&planted).unwrap();
    assert!(Journal::open(Path::new(MISSING_LIBRARY), &dir.0, &key).is_err());
    assert_eq!(before, fs::read(&planted).unwrap());
    if let Some(library) = test_library() {
        assert!(Journal::create(&library, &dir.0, &key).is_err());
        assert_eq!(before, fs::read(&planted).unwrap());
    }
}
