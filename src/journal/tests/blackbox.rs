//! Public journal + policy APIs only. No runtime, no fault injection.

use super::*;
use crate::policy::admission::{Decision, Request, Ticket};
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::ManualClock;
use crate::policy::identity::Origin;
use std::cell::RefCell;

const SOURCE: &str = "00000000-0000-4000-8000-000000000004";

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

fn ready<'c>(clock: &'c ManualClock) -> PolicyAuthority<&'c ManualClock> {
    let mut authority = PolicyAuthority::new(clock);
    authority.activate_policy(&grant()).unwrap();
    authority.verify_session();
    authority.resume().unwrap();
    authority
}

fn ticket(authority: &mut PolicyAuthority<&ManualClock>) -> Ticket {
    let identity = atlas();
    let source = SourceId::parse(SOURCE).unwrap();
    match authority.admit(&Request {
        source: &source,
        identity: &identity,
        want: Want::Text,
    }) {
        Decision::Admit(ticket) => ticket,
        Decision::Deny(reason) => panic!("{reason:?}"),
    }
}

fn stamp(mut submission: JournalSubmission, epochs: Epochs) -> JournalSubmission {
    submission.epochs = epochs;
    submission.metadata["authorization"]["policy_epoch"] = json!(epochs.policy.get().to_string());
    submission.metadata["authorization"]["source_epoch"] = json!(epochs.source.get().to_string());
    submission.metadata["authorization"]["session_epoch"] = json!(epochs.session.get().to_string());
    submission
}

fn live<'a>(
    authority: &'a RefCell<PolicyAuthority<&'a ManualClock>>,
) -> impl Fn(&SourceId, Epochs) -> Result<(), GapReason> + 'a {
    move |source, epochs| {
        authority
            .borrow()
            .recheck(source, epochs)
            .map_err(DenyReason::gap_reason)
    }
}

fn empty(journal: &Journal) {
    assert_eq!(journal.inspect(&workspace()).unwrap().observations, 0);
    assert!(journal.search(&workspace(), CANARY, 10).unwrap().is_empty());
}

#[test]
fn pause_inside_commit_via_policy_recheck_writes_nothing() {
    let clock = ManualClock::new(0);
    let authority = RefCell::new(ready(&clock));
    let epochs = ticket(&mut authority.borrow_mut()).epochs();
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = stamp(submitted(&journal, CANARY, "personal", DATE, false), epochs);
    register(&mut journal, &submission);
    let id = submission.id.clone();
    assert!(matches!(
        journal.accept(submission, &live(&authority)),
        Acceptance::Accepted(_)
    ));
    let pausing = |source: &SourceId, epochs: Epochs| {
        let mut gate = authority.borrow_mut();
        let result = gate.recheck(source, epochs).map_err(DenyReason::gap_reason);
        if result.is_ok() {
            gate.pause();
        }
        result
    };
    assert_eq!(
        journal.commit_accepted(&id, &pausing),
        Some(Outcome::RevokedInFlight(GapReason::Paused))
    );
    assert!(journal.commit_accepted(&id, &live(&authority)).is_none());
    empty(&journal);
    scan_encrypted(&fixture.directory, CANARY.as_bytes());
}

#[test]
fn retire_generation_revokes_accepted_work() {
    let clock = ManualClock::new(0);
    let authority = RefCell::new(ready(&clock));
    let epochs = ticket(&mut authority.borrow_mut()).epochs();
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = stamp(submitted(&journal, CANARY, "personal", DATE, false), epochs);
    register(&mut journal, &submission);
    let id = submission.id.clone();
    assert!(matches!(
        journal.accept(submission, &live(&authority)),
        Acceptance::Accepted(_)
    ));
    authority.borrow_mut().retire_generation();
    assert_eq!(
        journal.commit_accepted(&id, &live(&authority)),
        Some(Outcome::RevokedInFlight(GapReason::PolicyExcluded))
    );
    empty(&journal);
    let identity = atlas();
    let source = SourceId::parse(SOURCE).unwrap();
    assert!(matches!(
        authority.borrow_mut().admit(&Request {
            source: &source,
            identity: &identity,
            want: Want::Text,
        }),
        Decision::Admit(_)
    ));
}

#[test]
fn forget_vs_in_flight_needs_authority_revoke() {
    let clock = ManualClock::new(0);
    let authority = RefCell::new(ready(&clock));
    let epochs = ticket(&mut authority.borrow_mut()).epochs();
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let committed = stamp(submitted(&journal, CANARY, "personal", DATE, false), epochs);
    register(&mut journal, &committed);
    let committed_id = committed.id.clone();
    assert!(matches!(
        journal.accept(committed, &live(&authority)),
        Acceptance::Accepted(_)
    ));
    assert!(matches!(
        journal.commit_accepted(&committed_id, &live(&authority)),
        Some(Outcome::Committed { .. })
    ));
    let pending = stamp(submitted(&journal, CANARY, "personal", DATE, false), epochs);
    let pending_id = pending.id.clone();
    assert!(matches!(
        journal.accept(pending, &live(&authority)),
        Acceptance::Accepted(_)
    ));
    assert_eq!(journal.inspect(&workspace()).unwrap().observations, 1);
    assert_eq!(
        journal
            .forget(&Forget::All, || Err(GapReason::Paused))
            .unwrap_err(),
        "forget_authority_not_revoked"
    );
    assert_eq!(journal.inspect(&workspace()).unwrap().observations, 1);
    assert_eq!(journal.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(
        journal
            .forget(&Forget::All, || {
                authority.borrow_mut().retire_generation();
                Ok(())
            })
            .unwrap(),
        1
    );
    empty(&journal);
    assert_eq!(
        journal.commit_accepted(&pending_id, &live(&authority)),
        Some(Outcome::RevokedInFlight(GapReason::SourceChanged))
    );
    drop(journal);
    assert!(
        fixture
            .reopen()
            .search(&workspace(), CANARY, 10)
            .unwrap()
            .is_empty()
    );
}
