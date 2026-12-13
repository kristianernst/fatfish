//! Consent is explicit, persisted, and independent of stored items.

use super::*;

fn raw(engine: &Engine) -> Option<String> {
    engine.journal.read_source_consent().unwrap()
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
    assert!(engine.journal.gaps().unwrap().is_empty());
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
    assert!(engine.journal.gaps().unwrap().is_empty());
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

/// A gap on a source that was never configured is still a gap, and not consent.
#[test]
fn a_never_configured_source_with_a_gap_is_not_listed() {
    let home = Home::at(unix_ns("2026-10-08T08:00:00Z"));
    let engine = home.created();
    engine.journal.insert_gap(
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
    assert!(engine.journal.gaps().unwrap().is_empty());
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
        .journal
        .store_source_consent(r#"{"mail":"enabled"}"#)
        .unwrap();
    assert_eq!(engine.status().err().expect("refused").code, "internal");
    let line = br#"{"v":1,"feeder":"note","text":"nope"}"#;
    assert_eq!(engine.ingest(line).unwrap_err().code, "internal");
}

/// Disabling or pausing a source clears its old coverage gap from global `Continuity::Gap`
/// and `open_gap()` (context exit 4); re-enabling the source surfaces it again until a new
/// item closes it.
#[test]
fn disabled_or_paused_source_does_not_keep_global_continuity_in_gap() {
    let home = Home::at(unix_ns("2026-10-08T08:00:00Z"));
    let mut engine = home.init();
    assert!(matches!(
        engine
            .ingest(br#"{"v":1,"feeder":"note","text":"steady note"}"#)
            .unwrap()[..],
        [Status::Ok(_)]
    ));
    home.set("2026-10-08T08:05:00Z");
    assert_eq!(
        engine
            .ingest(br#"{"v":1,"feeder":"git","gap":true}"#)
            .unwrap(),
        [Status::Gap]
    );
    assert!(matches!(
        engine.status().unwrap().continuity,
        Continuity::Gap(Gap {
            feeder: Some(Feeder::Git),
            ..
        })
    ));
    assert!(engine.open_gap().unwrap().is_some());

    // Pausing git clears global Gap and context open_gap.
    engine.set_source(Feeder::Git, Ask::Pause).unwrap();
    let paused_health = engine.status().unwrap();
    assert!(matches!(
        paused_health.continuity,
        Continuity::Healthy { .. }
    ));
    assert!(engine.open_gap().unwrap().is_none());

    // Disabling git also keeps global continuity Healthy and open_gap empty.
    engine.set_source(Feeder::Git, Ask::Disable).unwrap();
    let off_health = engine.status().unwrap();
    assert!(matches!(off_health.continuity, Continuity::Healthy { .. }));
    assert!(engine.open_gap().unwrap().is_none());

    // Re-enabling git surfaces the unclosed gap again.
    engine.set_source(Feeder::Git, Ask::Enable).unwrap();
    assert!(matches!(
        engine.status().unwrap().continuity,
        Continuity::Gap(Gap {
            feeder: Some(Feeder::Git),
            ..
        })
    ));
    assert!(engine.open_gap().unwrap().is_some());
}

#[test]
fn all_sources_publishes_one_choice_and_revokes_adapters_and_pixels_together() {
    let home = Home::new();
    let mut engine = home.created();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    engine.set_source(Feeder::Note, Ask::Pause).unwrap();
    engine.set_feed_roots(&["/fixture".into()]).unwrap();
    let start = engine.sync_token().unwrap().feed_epoch;
    let adapters = &["pi", "amp", "pi"];
    assert!(engine.set_all_sources(true, true, &["bad\nname"]).is_err());
    assert_eq!(states(&engine), [(Feeder::Note, "paused")]);
    assert!(
        engine
            .set_all_sources(true, false, adapters)
            .unwrap()
            .changed
    );
    assert!(!engine.window_images_enabled().unwrap());
    assert_eq!(engine.sync_token().unwrap().feed_epoch, start + 1);
    assert!(
        engine
            .set_all_sources(true, true, adapters)
            .unwrap()
            .changed
    );
    assert!(
        !engine
            .set_all_sources(true, true, adapters)
            .unwrap()
            .changed
    );
    drop(engine);
    let mut engine = home.open().unwrap();
    assert_eq!(engine.sync_token().unwrap().feed_epoch, start + 2);
    for f in Feeder::ALL {
        assert_eq!(engine.source_hold(f).unwrap(), None);
    }
    assert!(engine.window_images_enabled().unwrap());
    assert_eq!(engine.agent_adapters().unwrap(), ["amp", "pi"]);
    assert!(
        !engine
            .set_all_sources(false, false, adapters)
            .unwrap()
            .capture_enabled
    );
    assert!(
        !engine
            .set_all_sources(false, false, adapters)
            .unwrap()
            .changed
    );
    assert_eq!(engine.sync_token().unwrap().feed_epoch, start + 3);
    assert!(engine.agent_adapters().unwrap().is_empty());
    assert_eq!(engine.feed_roots().unwrap(), ["/fixture"]);
    for f in Feeder::ALL {
        assert_eq!(engine.source_hold(f).unwrap(), Some(Hold::Off));
    }
    engine.set_source(Feeder::Window, Ask::Enable).unwrap();
    assert!(!engine.window_images_enabled().unwrap());
}
