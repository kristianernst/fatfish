//! The first SQLite use in a process must not race SQLCipher's own init.
//!
//! Each trial is a fresh child process (this binary re-run with `CHILD` set to a
//! marker naming its parent's pid), where `THREADS` threads leave a barrier together
//! and run the linked self-check first thing. A child that passes prints `SENTINEL`
//! on stdout, and the parent counts a trial as passed only with that line, so a child
//! that ran no test (for example, `TEST` drifted from the fn name) fails. Without the
//! `OnceLock` guard in `Connection::connect`, cold trials raced with
//! `selfcheck_key_status_1`.
//! The default `DEFAULT_TRIALS` (500) is the gate; `FATFISH_COLD_INIT_TRIALS` overrides
//! it with a positive integer.
use fatfish::storage::StorageProbe;
use std::env::VarError;
use std::process::Command;
use std::sync::{Arc, Barrier};

const CHILD: &str = "FATFISH_COLD_INIT_CHILD";
const TRIALS: &str = "FATFISH_COLD_INIT_TRIALS";
const DEFAULT_TRIALS: usize = 500;
const THREADS: usize = 32;
const TEST: &str = "sqlcipher_cold_init::concurrent_first_self_check_in_a_cold_process";
const SENTINEL: &str = "COLD_INIT_OK";

/// One cold trial: every thread's self-check must pass. Returns the failures.
fn trial() -> Vec<String> {
    let barrier = Arc::new(Barrier::new(THREADS));
    let threads: Vec<_> = (0..THREADS)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                match StorageProbe::inspect_linked() {
                    Ok(info) if info.eligible => None,
                    Ok(info) => Some(format!("ineligible:{:?}", info.self_check_error)),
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

/// The value a parent gives its children. Only a process whose parent is that pid
/// runs as a child, so a stray `CHILD` in the parent's own environment never matches.
fn child_marker(parent: u32) -> String {
    format!("child-of-{parent}")
}

/// `DEFAULT_TRIALS` when unset; anything but a positive integer fails the gate.
fn trials() -> usize {
    match std::env::var(TRIALS) {
        Err(VarError::NotPresent) => DEFAULT_TRIALS,
        Ok(value) => match value.parse() {
            Ok(trials) if trials > 0 => trials,
            _ => panic!("{TRIALS}={value:?} must be a positive integer"),
        },
        Err(VarError::NotUnicode(value)) => panic!("{TRIALS}={value:?} must be a positive integer"),
    }
}

#[test]
fn concurrent_first_self_check_in_a_cold_process() {
    if let Some(marker) = std::env::var_os(CHILD) {
        // A leaked value must not turn the gate into one quiet trial.
        assert_eq!(
            marker.to_str(),
            Some(child_marker(std::os::unix::process::parent_id()).as_str()),
            "{CHILD} is set but this process was not spawned by the cold-init gate; unset it"
        );
        let failures = trial();
        assert!(failures.is_empty(), "COLD_INIT_FAILURES {failures:?}");
        // On its own line so libtest's "test ... " prefix can't run into it.
        println!("\n{SENTINEL}");
        return;
    }
    let trials = trials();
    let marker = child_marker(std::process::id());
    let exe = std::env::current_exe().unwrap();
    // Spawn children from a private directory: macOS CoreFoundation scans the executable's
    // directory on first bundle init, which stalls if target/debug/deps holds 10k+ entries.
    let cold = crate::common::TempHome::new("cold-init");
    let child_exe = cold.root().join("it");
    std::fs::copy(&exe, &child_exe).unwrap();
    let mut failed = Vec::new();
    for index in 0..trials {
        let output = Command::new(&child_exe)
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD, &marker)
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
        } else if !String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim() == SENTINEL)
        {
            failed.push(format!(
                "trial {index}: child produced no {SENTINEL} sentinel; TEST name may not match the test fn"
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{}/{trials} cold trials failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}
