//! BRA-201: the first SQLite use in a process must not race SQLCipher's own init.
//!
//! Each trial is a fresh child process (this binary re-run with `CHILD` set), where
//! `THREADS` threads leave a barrier together and run the linked self-check first
//! thing. Without the once-guard in `SqlCipher::connection`, 0.4-3% of cold trials
//! failed with `selfcheck_key_status_1`. The default `DEFAULT_TRIALS` (500) is the
//! gate; `FATFISH_COLD_INIT_TRIALS` overrides it for more or fewer trials.
use fatfish_spikes::storage::StorageProbe;
use std::process::Command;
use std::sync::{Arc, Barrier};

const CHILD: &str = "FATFISH_COLD_INIT_CHILD";
const TRIALS: &str = "FATFISH_COLD_INIT_TRIALS";
const DEFAULT_TRIALS: usize = 500;
const THREADS: usize = 32;
const TEST: &str = "concurrent_first_self_check_in_a_cold_process";

/// One cold trial: every thread's self-check must pass. Returns the failures.
fn trial() -> Vec<String> {
    let barrier = Arc::new(Barrier::new(THREADS));
    let threads: Vec<_> = (0..THREADS)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                match StorageProbe::inspect_linked() {
                    Ok(manifest) if manifest["storage_test_eligible"] == true => None,
                    Ok(manifest) => Some(format!("ineligible:{}", manifest["self_check_error"])),
                    Err(reason) => Some(reason),
                }
            })
        })
        .collect();
    threads
        .into_iter()
        .filter_map(|thread| thread.join().unwrap())
        .collect()
}

#[test]
fn concurrent_first_self_check_in_a_cold_process() {
    if std::env::var_os(CHILD).is_some() {
        let failures = trial();
        assert!(failures.is_empty(), "COLD_INIT_FAILURES {failures:?}");
        return;
    }
    let trials = std::env::var(TRIALS)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_TRIALS);
    let exe = std::env::current_exe().unwrap();
    let mut failed = Vec::new();
    for index in 0..trials {
        let output = Command::new(&exe)
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).into_owned()
                + &String::from_utf8_lossy(&output.stderr);
            let line = text
                .lines()
                .find(|line| line.contains("COLD_INIT_FAILURES"))
                .unwrap_or("child failed without a report")
                .to_owned();
            failed.push(format!("trial {index}: {line}"));
        }
    }
    assert!(
        failed.is_empty(),
        "{}/{trials} cold trials failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}
