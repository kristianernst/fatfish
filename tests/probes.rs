use fatfish_spikes::{
    fixtures::FixtureRunner,
    session::{SessionProbe, Signal},
    storage::StorageProbe,
    window::{Geometry, WindowProbe},
};
use std::sync::{Arc, Barrier, Mutex};

#[test]
fn all_declared_synthetic_fixtures_pass() {
    let report = FixtureRunner::run().unwrap();
    assert_eq!(report["session_trace"].as_array().unwrap().len(), 13);
    assert_eq!(report["geometry"].as_array().unwrap().len(), 8);
    assert_eq!(report["m13_callins"]["status"], "M13_CALLINS_PASS");
    assert_eq!(report["m13_callins"]["live_ax"], false);
    assert_eq!(report["m13_callins"]["paths"].as_array().unwrap().len(), 2);
}

#[test]
fn late_worker_cannot_pass_after_block_acknowledgment() {
    let state = Arc::new(Mutex::new(SessionProbe::new()));
    state.lock().unwrap().enable_synthetic_fixture();
    let ticket = state.lock().unwrap().begin().unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let worker_state = state.clone();
    let worker_barrier = barrier.clone();
    let worker = std::thread::spawn(move || {
        worker_barrier.wait();
        worker_state
            .lock()
            .unwrap()
            .accepts_synthetic_callback(ticket)
    });
    state.lock().unwrap().signal(Signal::Sleep);
    barrier.wait();
    assert!(!worker.join().unwrap());
    assert!(state.lock().unwrap().begin().is_none());
}

#[test]
fn every_block_position_rejects_old_source_and_epoch() {
    for changes_before in 0..5 {
        for changes_after in 0..5 {
            let mut state = SessionProbe::new();
            state.enable_synthetic_fixture();
            let ticket = state.begin().unwrap();
            for _ in 0..changes_before {
                state.source_changed();
            }
            state.signal(Signal::Unknown);
            state.enable_synthetic_fixture();
            for _ in 0..changes_after {
                state.source_changed();
            }
            assert!(!state.accepts_synthetic_callback(ticket));
        }
    }
}

#[test]
fn pixel_oracle_rejects_foreign_content_and_wrong_source() {
    let mut pixels = [0, 255, 0, 255].repeat(16);
    assert!(WindowProbe::pixels_match(&pixels, 4, 4, 1));
    assert!(!WindowProbe::pixels_match(&pixels, 4, 4, 2));
    pixels[0] = 255; // forbidden magenta overlay marker
    assert!(!WindowProbe::pixels_match(&pixels, 4, 4, 1));
}

#[test]
fn malformed_pixels_and_unknown_geometry_are_denied() {
    assert!(!WindowProbe::pixels_match(&[], 0, 0, 1));
    assert!(!WindowProbe::pixels_match(&[0; 4], usize::MAX, 2, 1));
    assert!(!WindowProbe::pixels_match(&[0; 4], 1, 1, 99));
    for scale in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
        assert!(
            WindowProbe::dimensions(Geometry {
                x: 0.0,
                y: 0.0,
                width: 640.0,
                height: 400.0,
                scale,
                mixed_scale: false
            })
            .is_none()
        );
    }
}

#[test]
fn native_epoch_discards_callback_after_transition() {
    let pixels = [0, 255, 0, 255];
    let epoch = fatfish_spikes::ff_epoch();
    fatfish_spikes::ff_session_event(3);
    // SAFETY: pixels is initialized immutable RGBA and lives through the call.
    assert!(!unsafe { fatfish_spikes::ff_check_pixels(pixels.as_ptr(), 4, 1, 1, 1, epoch) });
}

#[test]
fn missing_library_cannot_create_or_reset_store() {
    let path = std::env::temp_dir().join(format!("fatfish-missing-library-{}", std::process::id()));
    assert!(!path.exists());
    let result = StorageProbe::exercise(
        "/fatfish/nonexistent/library.dylib",
        path.to_str().unwrap(),
        &[1; 32],
        true,
    );
    assert!(result.is_err());
    assert!(!path.exists());
}

#[cfg(target_os = "macos")]
const PLATFORM_SQLITE: &str = "/usr/lib/libsqlite3.dylib";
#[cfg(target_os = "linux")]
const PLATFORM_SQLITE: &str = "/usr/lib/x86_64-linux-gnu/libsqlite3.so.0";

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn platform_sqlite_is_rejected_before_any_disk_database() {
    let report = StorageProbe::inspect(PLATFORM_SQLITE).unwrap();
    assert_eq!(report["encryption_present"], false);
    assert_eq!(report["storage_test_eligible"], false);
    let directory =
        std::env::temp_dir().join(format!("fatfish-plain-sqlite-{}", std::process::id()));
    assert!(!directory.exists());
    assert!(
        StorageProbe::exercise(PLATFORM_SQLITE, directory.to_str().unwrap(), &[1; 32], true)
            .is_err()
    );
    assert!(!directory.exists());
}
