//! Consent is explicit, persisted, and independent of stored items.

use super::*;

fn raw(engine: &Engine) -> Option<String> {
    engine.runtime.sink().read_source_consent().unwrap()
}

fn states(engine: &Engine) -> Vec<(Feeder, &'static str)> {
    engine
        .status()
        .unwrap()
        .sources
        .iter()
        .map(|s| {
            let name = match s.state {
                State::Live => "live",
                State::Idle => "idle",
                State::Failed => "failed",
                State::Enabled => "enabled",
                State::Paused => "paused",
                State::Off => "off",
            };
            (s.feeder, name)
        })
        .collect()
}

#[test]
fn opening_a_store_does_not_enable_anything() {
    let home = Home::new();
    let engine = home.created();
    assert_eq!(raw(&engine), None);
    let health = engine.status().unwrap();
    assert!(!health.capture_enabled);
    assert!(health.sources.is_empty());
    assert!(matches!(health.continuity, Continuity::FirstRun));
}

#[test]
fn enable_disable_pause_resume_round_trip_across_reopen() {
    let home = Home::new();
    let mut engine = home.created();
    let set = engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    assert!(set.changed && set.capture_enabled);
    assert_eq!(set.state, Consent::Enabled);
    let again = engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    assert!(!again.changed);
    assert_eq!(raw(&engine).as_deref(), Some(r#"{"note":"enabled"}"#));
    drop(engine);

    let mut engine = home.open().unwrap();
    assert_eq!(states(&engine), [(Feeder::Note, "enabled")]);
    assert!(engine.status().unwrap().capture_enabled);
    let paused = engine.set_source(Feeder::Note, Ask::Pause).unwrap();
    assert!(paused.changed && paused.capture_enabled);
    assert_eq!(paused.state, Consent::Paused);
    let held = engine.set_source(Feeder::Note, Ask::Pause).unwrap();
    assert!(!held.changed);
    drop(engine);

    let mut engine = home.open().unwrap();
    assert_eq!(states(&engine), [(Feeder::Note, "paused")]);
    assert!(matches!(
        engine.status().unwrap().continuity,
        Continuity::FirstRun
    ));
    let resumed = engine.set_source(Feeder::Note, Ask::Resume).unwrap();
    assert_eq!(resumed.state, Consent::Enabled);
    let off = engine.set_source(Feeder::Note, Ask::Disable).unwrap();
    assert_eq!(
        (off.state, off.capture_enabled, off.changed),
        (Consent::Off, false, true)
    );
    let still = engine.set_source(Feeder::Note, Ask::Disable).unwrap();
    assert!(!still.changed);
    drop(engine);

    let engine = home.open().unwrap();
    assert_eq!(raw(&engine).as_deref(), Some(r#"{"note":"off"}"#));
    assert_eq!(states(&engine), [(Feeder::Note, "off")]);
    assert!(!engine.status().unwrap().capture_enabled);
}

#[test]
fn pause_and_resume_need_consent() {
    let home = Home::new();
    let mut engine = home.created();
    assert_eq!(
        engine.set_source(Feeder::Git, Ask::Pause).unwrap_err().code,
        "source_disabled"
    );
    engine.set_source(Feeder::Git, Ask::Disable).unwrap();
    let error = engine.set_source(Feeder::Git, Ask::Resume).unwrap_err();
    assert_eq!((error.code, error.exit_code()), ("source_disabled", 1));
    assert_eq!(error.feeder.as_deref(), Some("git"));
    assert_eq!(raw(&engine).as_deref(), Some(r#"{"git":"off"}"#));
}

#[test]
fn ingest_and_forget_do_not_change_consent() {
    let home = Home::new();
    let mut engine = home.created();
    let line = br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#;
    let refused = engine.ingest(line).unwrap();
    assert!(matches!(
        refused[..],
        [Status::Refused {
            feeder: Feeder::Note,
            hold: Hold::Off
        }]
    ));
    assert!(engine.recent(&Query::default()).unwrap().is_empty());
    assert!(engine.runtime.sink().gaps().unwrap().is_empty());
    assert_eq!(raw(&engine), None);

    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    let before = raw(&engine);
    assert!(matches!(engine.ingest(line).unwrap()[..], [Status::Ok(_)]));
    assert_eq!(raw(&engine), before);
    engine.set_source(Feeder::Note, Ask::Pause).unwrap();
    let paused = raw(&engine);
    let held = engine.ingest(line).unwrap();
    assert!(matches!(
        held[..],
        [Status::Refused {
            feeder: Feeder::Note,
            hold: Hold::Paused
        }]
    ));
    assert!(engine.runtime.sink().gaps().unwrap().is_empty());
    assert_eq!(raw(&engine), paused);
    assert_eq!(engine.recent(&Query::default()).unwrap().len(), 1);

    engine.set_source(Feeder::Note, Ask::Resume).unwrap();
    engine.set_source(Feeder::Git, Ask::Enable).unwrap();
    let both = raw(&engine);
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), gone(1, 0));
    assert_eq!(engine.forget(&Selector::All), gone(0, 0));
    assert_eq!(raw(&engine), both);
    assert_eq!(
        states(&engine),
        [(Feeder::Git, "enabled"), (Feeder::Note, "enabled")]
    );
    assert!(engine.status().unwrap().capture_enabled);
}

/// Forget-all must not drop a source the person enabled.
#[test]
fn an_enabled_source_stays_listed_after_forget_all() {
    let home = Home::new();
    let mut engine = home.created();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    let line = br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#;
    assert!(matches!(engine.ingest(line).unwrap()[..], [Status::Ok(_)]));
    assert_eq!(engine.forget(&Selector::All), gone(1, 0));
    let health = engine.status().unwrap();
    assert!(health.capture_enabled);
    assert!(matches!(health.continuity, Continuity::FirstRun));
    assert_eq!(states(&engine), [(Feeder::Note, "enabled")]);
}

/// Items and no consent row stay off. Status names each source and writes nothing.
#[test]
fn an_old_journal_with_items_and_no_consent_lists_sources_off() {
    let git = br#"{"v":1,"feeder":"git","text":"Fix footer","ref":"abc","locator":"site"}"#;
    let note = br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#;

    let home = Home::new();
    let mut engine = home.created();
    engine.set_source(Feeder::Git, Ask::Enable).unwrap();
    assert!(matches!(engine.ingest(git).unwrap()[..], [Status::Ok(_)]));
    engine.runtime.sink_mut().clear_source_consent().unwrap();
    let health = engine.status().unwrap();
    assert!(!health.capture_enabled);
    assert_eq!(raw(&engine), None);
    assert_eq!(states(&engine), [(Feeder::Git, "off")]);
    assert_eq!(
        upgrade_line(&health.upgraded),
        "Sources were turned off by the consent upgrade. Run fatfish source enable git"
    );
    assert!(matches!(
        engine.ingest(git).unwrap()[..],
        [Status::Refused {
            feeder: Feeder::Git,
            hold: Hold::Off
        }]
    ));
    assert_eq!(raw(&engine), None);

    let home = Home::new();
    let mut engine = home.created();
    engine.set_source(Feeder::Git, Ask::Enable).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    assert!(matches!(engine.ingest(git).unwrap()[..], [Status::Ok(_)]));
    assert!(matches!(engine.ingest(note).unwrap()[..], [Status::Ok(_)]));
    engine.runtime.sink_mut().clear_source_consent().unwrap();
    let health = engine.status().unwrap();
    assert!(!health.capture_enabled);
    assert!(matches!(health.continuity, Continuity::Healthy { .. }));
    assert_eq!(raw(&engine), None);
    assert_eq!(
        states(&engine),
        [(Feeder::Git, "off"), (Feeder::Note, "off")]
    );
    assert!(health.sources.iter().all(|s| s.feeder != Feeder::Window));
    assert_eq!(
        upgrade_line(&health.upgraded),
        "Sources were turned off by the consent upgrade. Run fatfish source enable git and fatfish source enable notes"
    );
    assert_eq!(
        upgrade_line(&[Feeder::Git, Feeder::Note, Feeder::Window]),
        "Sources were turned off by the consent upgrade. Run fatfish source enable git, fatfish source enable notes, and fatfish source enable window"
    );
    drop(engine);
    let engine = home.open().unwrap();
    assert_eq!(raw(&engine), None);
    assert!(!engine.status().unwrap().capture_enabled);
}

/// A gap on a source that was never configured is still a gap, and not consent.
#[test]
fn a_never_configured_source_with_a_gap_is_not_listed() {
    let home = Home::at(unix_ns("2026-10-08T08:00:00Z"));
    let engine = home.created();
    engine.runtime.sink().insert_gap(
        "00000000-0000-4000-8000-000000000099",
        "2026-10-08T08:00:00Z",
        "adapter_unavailable",
        Some("note"),
    );
    let health = engine.status().unwrap();
    let Continuity::Gap(gap) = &health.continuity else {
        panic!("no gap");
    };
    assert_eq!(gap.feeder, Some(Feeder::Note));
    assert!(health.sources.is_empty());
    assert!(!health.capture_enabled);
    assert_eq!(raw(&engine), None);
}

#[test]
fn paused_and_off_are_not_coverage_gaps() {
    let home = Home::new();
    let mut engine = home.created();
    engine.set_source(Feeder::Git, Ask::Enable).unwrap();
    engine.set_source(Feeder::Git, Ask::Pause).unwrap();
    engine.set_source(Feeder::Note, Ask::Disable).unwrap();
    let health = engine.status().unwrap();
    assert!(health.capture_enabled);
    assert!(matches!(health.continuity, Continuity::FirstRun));
    assert!(engine.runtime.sink().gaps().unwrap().is_empty());
    assert_eq!(
        states(&engine),
        [(Feeder::Git, "paused"), (Feeder::Note, "off")]
    );
    assert!(health.sources.iter().all(|s| s.feeder != Feeder::Window));
}

#[test]
fn a_bad_consent_row_fails_closed() {
    let home = Home::new();
    let mut engine = home.created();
    engine
        .runtime
        .sink_mut()
        .store_source_consent(r#"{"shell":"enabled"}"#)
        .unwrap();
    assert_eq!(engine.status().err().expect("refused").code, "internal");
    let line = br#"{"v":1,"feeder":"note","text":"nope"}"#;
    assert_eq!(engine.ingest(line).unwrap_err().code, "internal");
}
