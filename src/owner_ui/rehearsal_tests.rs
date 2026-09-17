use super::*;
use crate::policy::clock::ManualClock;
use crate::runtime::ax::{AxNode, FIRST_SUPPORTED_BUNDLE, app_tree, text_area};
use std::cell::Cell;
use std::sync::Arc;

const PID: i32 = 73001;
const ALLOWED: &str = "bra73allowedtext";
const FORBIDDEN: &str = "bra73forbiddenneighbor";

struct Fixture {
    cipher: VerifiedCipher,
    directory: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fatfish-bra73-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        Self {
            cipher: VerifiedCipher::test_fixture().unwrap(),
            directory,
            key: random_key().unwrap(),
        }
    }

    fn tree(&self) -> AxNode {
        app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            vec![
                ("w1".into(), false, text_area(ALLOWED)),
                ("w2".into(), true, text_area(FORBIDDEN)),
            ],
        )
    }

    fn panel(
        &self,
        create: bool,
        clock: Arc<ManualClock>,
        seconds: u64,
        tree: AxNode,
    ) -> OwnerPanel {
        let controls = OwnerControls::synthetic_rehearsal(
            &self.cipher,
            &self.directory,
            self.key.as_ref(),
            create,
            RehearsalConfig::textedit(PID, 1, "w1", seconds).unwrap(),
            tree,
            clock,
        )
        .unwrap();
        let mut panel = OwnerPanel::wrap(controls);
        if !create {
            panel.last = Last::Pause;
        }
        panel
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(0))
}

fn start(panel: &mut OwnerPanel) {
    panel.command("enroll", "").unwrap();
    panel.command("start", "").unwrap();
}

#[test]
fn rehearsal_controls_use_bound_ax_journal_and_reopen_paused() {
    let fixture = Fixture::new("controls");
    let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
    assert_eq!(panel.command("start", ""), Err("not_enrolled".into()));
    assert_eq!(panel.rehearsal_tick(|| true)["acquired"], 0);
    start(&mut panel);
    assert_eq!(panel.view().permitted, "TextEdit window");
    assert_eq!(
        panel.command("record", FORBIDDEN),
        Err("rehearsal_marker_disabled".into())
    );
    let report = panel.rehearsal_tick(|| true);
    assert_eq!(report["committed"], 1);
    assert_eq!(report["live_ax"], false);
    assert_eq!(report["capture_enabled"], false);
    let diagnostic = report.to_string();
    for secret in [ALLOWED, FORBIDDEN, "w1", "w2"] {
        assert!(!diagnostic.contains(secret));
    }
    panel.command("inspect", ALLOWED).unwrap();
    assert_eq!(panel.hits.len(), 1);
    panel.command("inspect", FORBIDDEN).unwrap();
    assert!(panel.hits.is_empty());
    panel.command("pause", "").unwrap();
    assert_eq!(panel.view().happening, "Pausing…");
    assert_eq!(panel.rehearsal_tick(|| true)["acquired"], 1);
    panel.command("poll", "").unwrap();
    assert_eq!(panel.view().happening, "Paused");
    panel.command("start", "").unwrap();
    panel.command("revoke", "").unwrap();
    assert_eq!(panel.view().happening, "Paused");
    assert_eq!(panel.view().permitted, "revoked");
    panel.command("enroll", "").unwrap();
    assert_eq!(panel.rehearsal_tick(|| true)["acquired"], 1);
    panel.command("start", "").unwrap();
    panel.command("stop", "").unwrap();
    assert_eq!(panel.rehearsal_tick(|| true)["acquired"], 1);
    panel.command("close", "").unwrap();
    assert!(panel.stop_completed);
    drop(panel);
    let mut reopened = fixture.panel(false, clock(), 600, fixture.tree());
    assert_eq!(reopened.view().happening, "Paused");
    assert_eq!(reopened.rehearsal_tick(|| true)["acquired"], 0);
    reopened.command("inspect", ALLOWED).unwrap();
    assert_eq!(reopened.hits.len(), 1);
    reopened.command("forget", "").unwrap();
    reopened.command("inspect", ALLOWED).unwrap();
    assert!(reopened.hits.is_empty());
    assert_eq!(reopened.view().permitted, "TextEdit window");
    crate::Report::emit(json!({"status":"OWNER_AX_REHEARSAL_SYNTHETIC_PASS",
        "bound_window_only":true,"pause_stop_revoke_close":true,"reopens_paused":true,
        "forget_search_absent":true,"live_ax":false,"capture_enabled":false,
        "physical_lifecycle":"NOT_RUN","release_approved":false}));
}

#[test]
fn rehearsal_reopen_with_changed_binding_requires_new_enrollment() {
    for (name, pid, token) in [
        ("process", PID + 1, "w1"),
        ("window", PID, "w2"),
        ("selection", PID, "ax-session-new-selection"),
    ] {
        let fixture = Fixture::new(&format!("rebind-{name}"));
        let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
        start(&mut panel);
        assert_eq!(panel.rehearsal_tick(|| true)["committed"], 1);
        panel.command("close", "").unwrap();
        drop(panel);
        let controls = OwnerControls::synthetic_rehearsal(
            &fixture.cipher,
            &fixture.directory,
            fixture.key.as_ref(),
            false,
            RehearsalConfig::textedit(pid, 1, token, 600).unwrap(),
            app_tree(
                pid,
                FIRST_SUPPORTED_BUNDLE,
                vec![(token.into(), true, text_area(ALLOWED))],
            ),
            clock(),
        )
        .unwrap();
        let mut reopened = OwnerPanel::wrap(controls);
        assert_eq!(
            reopened
                .controls
                .as_ref()
                .unwrap()
                .snapshot()
                .recording
                .confirmed,
            Confirmed::Paused
        );
        reopened.command("inspect", ALLOWED).unwrap();
        assert_eq!(reopened.hits.len(), 1);
        assert_eq!(reopened.command("start", ""), Err("not_enrolled".into()));
        assert_eq!(reopened.rehearsal_tick(|| true)["acquired"], 0);
        reopened.command("enroll", "").unwrap();
        assert_eq!(reopened.rehearsal_tick(|| true)["acquired"], 0);
        reopened.command("start", "").unwrap();
        assert_eq!(reopened.rehearsal_tick(|| true)["committed"], 1);
    }
}

#[test]
fn rehearsal_expiry_after_acquire_discards_pending_and_releases_writer() {
    let fixture = Fixture::new("late-deadline");
    let clock = clock();
    let mut panel = fixture.panel(true, clock.clone(), 1, fixture.tree());
    start(&mut panel);
    let calls = Cell::new(0);
    let report = panel.rehearsal_tick(|| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            clock.advance(1_000_000_000);
        }
        true
    });
    assert_eq!(calls.get(), 2);
    assert_eq!(report["reason"], "rehearsal_deadline");
    assert_eq!(report["acquired"], 1);
    assert_eq!(report["committed"], 0);
    assert_eq!(report["journal_open"], false);
    assert!(panel.blocked && panel.stop_completed && panel.hits.is_empty());
    assert_eq!(panel.command("start", ""), Err("session_blocked".into()));
    assert!(panel.rehearsal_tick(|| true).is_null());
    let mut reopened = fixture.panel(false, Arc::new(ManualClock::new(0)), 1, fixture.tree());
    reopened.command("inspect", ALLOWED).unwrap();
    assert!(reopened.hits.is_empty());
    assert_eq!(reopened.view().happening, "Paused");
}

#[test]
fn rehearsal_permission_loss_before_or_after_acquire_blocks_without_commit() {
    for loss_at in [1, 2] {
        let fixture = Fixture::new(&format!("permission-{loss_at}"));
        let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
        start(&mut panel);
        let calls = Cell::new(0);
        let report = panel.rehearsal_tick(|| {
            calls.set(calls.get() + 1);
            calls.get() != loss_at
        });
        assert_eq!(report["reason"], "rehearsal_authority_lost");
        assert_eq!(report["acquired"], loss_at - 1);
        assert_eq!(report["committed"], 0);
        assert_eq!(report["journal_open"], false);
        let mut reopened = fixture.panel(false, clock(), 600, fixture.tree());
        reopened.command("inspect", "").unwrap();
        assert!(reopened.hits.is_empty());
    }
}

#[test]
fn rehearsal_binding_retained_across_pause_and_stop() {
    let fixture = Fixture::new("bind-retain");
    let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
    start(&mut panel);
    assert_eq!(panel.rehearsal_tick(|| true)["committed"], 1);
    panel.command("pause", "").unwrap();
    let pausing = panel.rehearsal_tick(|| true);
    assert_eq!(pausing["status"], "REHEARSAL_SAMPLE");
    assert_eq!(pausing["committed"], 1);
    assert!(!panel.blocked);
    panel.command("poll", "").unwrap();
    assert_eq!(panel.rehearsal_tick(|| true)["committed"], 1);
    panel.command("start", "").unwrap();
    assert_eq!(panel.rehearsal_tick(|| true)["committed"], 2);
    panel.command("stop", "").unwrap();
    let stopped = panel.rehearsal_tick(|| true);
    assert_eq!(stopped["status"], "REHEARSAL_SAMPLE");
    assert_eq!(stopped["committed"], 2);
    assert!(!panel.blocked && panel.controls.is_some());
    panel.command("start", "").unwrap();
    assert_eq!(panel.rehearsal_tick(|| true)["committed"], 3);
    panel.command("inspect", ALLOWED).unwrap();
    assert_eq!(panel.hits.len(), 3);
    panel.command("inspect", FORBIDDEN).unwrap();
    assert!(panel.hits.is_empty());
}

#[test]
fn rehearsal_paused_or_stopped_binding_loss_blocks_before_same_token_replacement() {
    for (name, stop) in [("pause", false), ("stop", true)] {
        let fixture = Fixture::new(&format!("bind-loss-{name}"));
        let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
        start(&mut panel);
        assert_eq!(panel.rehearsal_tick(|| true)["committed"], 1);
        if stop {
            panel.command("stop", "").unwrap();
        } else {
            panel.command("pause", "").unwrap();
            panel.command("poll", "").unwrap();
        }
        panel
            .controls
            .as_mut()
            .unwrap()
            .replace_rehearsal_tree(app_tree(
                PID,
                FIRST_SUPPORTED_BUNDLE,
                vec![("w2".into(), true, text_area(FORBIDDEN))],
            ));
        let report = panel.rehearsal_tick(|| true);
        assert_eq!(report["reason"], "rehearsal_binding_lost");
        assert!(panel.blocked && panel.controls.is_none());
        assert_eq!(panel.command("start", ""), Err("session_blocked".into()));
        let mut reopened = fixture.panel(
            false,
            clock(),
            600,
            app_tree(
                PID,
                FIRST_SUPPORTED_BUNDLE,
                vec![("w1".into(), true, text_area("bra73replacementwindow"))],
            ),
        );
        reopened.command("inspect", ALLOWED).unwrap();
        assert_eq!(reopened.hits.len(), 1);
        reopened
            .command("inspect", "bra73replacementwindow")
            .unwrap();
        assert!(reopened.hits.is_empty());
        reopened.command("inspect", FORBIDDEN).unwrap();
        assert!(reopened.hits.is_empty());
    }
}

#[test]
fn rehearsal_close_ack_survives_later_deadline_expiry() {
    let fixture = Fixture::new("close-deadline");
    let clock = clock();
    let mut panel = fixture.panel(true, clock.clone(), 1, fixture.tree());
    start(&mut panel);
    assert_eq!(panel.rehearsal_tick(|| true)["committed"], 1);
    clock.advance(1_000_000_000);
    assert_eq!(panel.command("close", ""), Ok(()));
    assert!(panel.closed && panel.stop_completed);
    assert_ne!(panel.view().failure, Some("stop_not_confirmed"));
    assert!(panel.controls.is_none());
    assert_eq!(panel.command("start", ""), Err("session_blocked".into()));
    assert_eq!(panel.command("close", ""), Ok(()));
    assert!(panel.stop_completed);
}

#[test]
fn rehearsal_missing_or_duplicate_window_never_falls_back_to_frontmost() {
    for duplicate in [false, true] {
        let fixture = Fixture::new(if duplicate { "duplicate" } else { "missing" });
        let tree = app_tree(
            PID,
            FIRST_SUPPORTED_BUNDLE,
            if duplicate {
                vec![
                    ("w1".into(), false, text_area(ALLOWED)),
                    ("w1".into(), true, text_area(FORBIDDEN)),
                ]
            } else {
                vec![("w2".into(), true, text_area(FORBIDDEN))]
            },
        );
        let mut panel = fixture.panel(true, clock(), 600, tree);
        start(&mut panel);
        let report = panel.rehearsal_tick(|| true);
        assert_eq!(report["reason"], "rehearsal_binding_lost");
        assert_eq!(report["acquired"], 0);
        assert_eq!(report["committed"], 0);
        assert!(panel.blocked && panel.controls.is_none());
    }
}

#[test]
fn rehearsal_native_session_event_clears_views_without_wake_resume() {
    let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
    let fixture = Fixture::new("session");
    let mut panel = fixture.panel(true, clock(), 600, fixture.tree());
    start(&mut panel);
    panel.rehearsal_tick(|| true);
    panel.command("inspect", ALLOWED).unwrap();
    assert_eq!(panel.hits.len(), 1);
    crate::OWNER.with(|slot| *slot.borrow_mut() = Some(panel));
    crate::ff_session_event(3);
    crate::ff_session_event(4);
    crate::OWNER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let panel = slot.as_mut().unwrap();
        assert!(panel.blocked && panel.controls.is_none() && panel.hits.is_empty());
        assert!(panel.rehearsal_tick(|| true).is_null());
    });
    let mut reopened = fixture.panel(false, clock(), 600, fixture.tree());
    reopened.command("inspect", ALLOWED).unwrap();
    assert_eq!(reopened.hits.len(), 1);
    assert_eq!(reopened.view().happening, "Paused");
    crate::OWNER.with(|slot| *slot.borrow_mut() = None);
}

#[test]
fn rehearsal_large_escaped_previews_fit_native_snapshot_and_search_full_text() {
    let fixture = Fixture::new("preview");
    let text = format!(
        "{}{} bra73tailmarker",
        "\u{1}".repeat(512),
        "🦀".repeat(20_000)
    );
    let tree = app_tree(
        PID,
        FIRST_SUPPORTED_BUNDLE,
        vec![("w1".into(), true, text_area(&text))],
    );
    let mut panel = fixture.panel(true, clock(), 600, tree);
    start(&mut panel);
    for expected in 1..=10 {
        let report = panel.rehearsal_tick(|| true);
        assert_eq!(report["committed"], expected, "{report}");
    }
    panel.command("inspect", "bra73tailmarker").unwrap();
    assert_eq!(panel.hits.len(), 10);
    assert!(
        panel
            .hits
            .iter()
            .all(|hit| hit.truncated && hit.text.len() <= 512)
    );
    assert!(!panel.hits[0].text.contains("bra73tailmarker"));
    assert!(serde_json::to_vec(&panel.view_json()).unwrap().len() < 65_536);
    crate::OWNER.with(|slot| *slot.borrow_mut() = Some(panel));
    let mut buffer = vec![0; 65_536];
    // SAFETY: buffer is writable and owned for this synchronous view call.
    let len = unsafe { crate::ff_owner_view(buffer.as_mut_ptr(), buffer.len()) };
    assert!(len > 0);
    let view: Value = serde_json::from_slice(&buffer[..len as usize]).unwrap();
    assert_eq!(view["hits"].as_array().unwrap().len(), 10);
    crate::OWNER.with(|slot| *slot.borrow_mut() = None);
}
