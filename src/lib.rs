pub mod fixtures;
pub mod journal;
pub mod owner;
pub mod owner_ui;
pub mod policy;
pub mod runtime;
pub mod session;
pub mod storage;
pub mod window;

use serde_json::{Value, json};
use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub struct Report;

impl Report {
    pub fn emit(value: Value) {
        // A closed pipe cannot panic across the native boundary.
        let mut out = io::stdout().lock();
        let _ = serde_json::to_writer(&mut out, &value);
        let _ = out.write_all(b"\n");
    }
}

static NATIVE_EPOCH: AtomicU64 = AtomicU64::new(0);
static CLOCK: OnceLock<Instant> = OnceLock::new();

/// Called synchronously on the AppKit main thread. Only integers cross the ABI.
#[unsafe(no_mangle)]
pub extern "C" fn ff_session_event(code: u32) -> u64 {
    let epoch = NATIVE_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
    let received_ns = CLOCK.get_or_init(Instant::now).elapsed().as_nanos() as u64;
    let event = match code {
        1 => "session_resign",
        2 => "session_active",
        3 => "will_sleep",
        4 => "did_wake",
        5 => "screens_sleep",
        6 => "screens_wake",
        7 => "permission_changed",
        8 => "fixture_source_changed",
        9 => "lock_or_session_unverified",
        10 => "key_access_unavailable",
        11 => "will_power_off",
        _ => "startup_or_unknown",
    };
    OWNER.with(|slot| {
        if let Some(owner) = slot.borrow_mut().as_mut() {
            let confirmed = owner.block_session();
            Report::emit(
                json!({"kind":"owner_session_block","event":event,"epoch":epoch,
                "barrier_confirmed":confirmed,"journal_open":false,"rust_views_cleared":true,
                "received_monotonic_ns":received_ns,
                "blocked_monotonic_ns":CLOCK.get_or_init(Instant::now).elapsed().as_nanos() as u64,
                "resume_requires_reopen":true,"capture_enabled":false}),
            );
        }
    });
    Report::emit(json!({"spike":"SP-01","kind":"native_signal","event":event,
        "epoch":epoch,"received_monotonic_ns":received_ns,
        "capture_enabled":false,"note":"receipt time is not OS lock time"}));
    epoch
}

#[unsafe(no_mangle)]
pub extern "C" fn ff_epoch() -> u64 {
    NATIVE_EPOCH.load(Ordering::SeqCst)
}

/// Evaluate a transient synthetic image. No pixel buffer is retained or logged.
///
/// # Safety
/// `data` must be valid, initialized, read-only RGBA8 memory for `len` bytes for
/// this synchronous call. It must not be mutated concurrently. Swift owns and
/// releases it after return. Call on the main thread; no Rust panic may unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_check_pixels(
    data: *const u8,
    len: usize,
    width: usize,
    height: usize,
    source: u32,
    epoch: u64,
) -> bool {
    if data.is_null() || len > window::WindowProbe::MAX_PIXELS * 4 || epoch != ff_epoch() {
        return false;
    }
    // SAFETY: the caller owns a live immutable buffer of len bytes, per the ABI.
    let rgba = unsafe { std::slice::from_raw_parts(data, len) };
    window::WindowProbe::pixels_match(rgba, width, height, source)
}

/// # Safety
/// Both paths are non-null NUL-terminated UTF-8 strings, live for the call;
/// `key` points to exactly 32 initialized bytes. No buffers are retained. The
/// native harness calls only with its synthetic Keychain item and fixture store.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_storage_probe(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
) -> i32 {
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: valid strings and key buffer are guaranteed by the native caller.
    let result = unsafe {
        let library = std::ffi::CStr::from_ptr(library).to_str();
        let directory = std::ffi::CStr::from_ptr(directory).to_str();
        match (library, directory) {
            (Ok(library), Ok(directory)) => {
                let key = std::slice::from_raw_parts(key, 32);
                storage::StorageProbe::exercise(library, directory, key, create)
            }
            _ => Err("invalid_path".into()),
        }
    };
    match result {
        Ok(report) => {
            Report::emit(report);
            0
        }
        Err(reason) => {
            Report::emit(json!({"spike":"SP-03","status":"BLOCKED","reason":reason,
                "capture_enabled":false,"reset_attempted":false}));
            2
        }
    }
}

/// # Safety
/// `library` is a NUL-terminated UTF-8 string, live for this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_sqlcipher_inspect(library: *const std::ffi::c_char) -> i32 {
    if library.is_null() {
        return 2;
    }
    // SAFETY: the native caller owns the string for the duration of this call.
    let result = unsafe { std::ffi::CStr::from_ptr(library) }
        .to_str()
        .map_err(|_| "invalid_path".into())
        .and_then(storage::StorageProbe::inspect);
    match result {
        Ok(report) => {
            let eligible = report["storage_test_eligible"] == true;
            Report::emit(report);
            if eligible { 0 } else { 2 }
        }
        Err(reason) => {
            Report::emit(json!({"spike":"SP-03","status":"BLOCKED","reason":reason,
                "capture_enabled":false,"disk_database_opened":false}));
            2
        }
    }
}

/// # Safety
/// Paths are NUL-terminated UTF-8 strings and `key` points to 32 initialized
/// bytes, all live for this synchronous call. Only synthetic fixtures are allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_journal_probe(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
) -> i32 {
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result = unsafe {
        match (
            std::ffi::CStr::from_ptr(library).to_str(),
            std::ffi::CStr::from_ptr(directory).to_str(),
        ) {
            (Ok(library), Ok(directory)) => journal::keyed_probe(
                std::path::Path::new(library),
                std::path::Path::new(directory),
                std::slice::from_raw_parts(key, 32),
                create,
            ),
            _ => Err("invalid_path".into()),
        }
    };
    match result {
        Ok(report) => {
            Report::emit(report);
            0
        }
        Err(reason) => {
            Report::emit(json!({"spike":"SP-03","status":"BLOCKED","reason":reason,
                "capture_enabled":false,"reset_attempted":false,"release_approved":false}));
            2
        }
    }
}

fn emit_hold(result: Result<Value, String>) -> i32 {
    match result {
        Ok(report) => {
            Report::emit(report);
            0
        }
        Err(reason) => {
            Report::emit(json!({"spike":"SP-03","status":"BLOCKED","reason":reason,
                "capture_enabled":false,"reset_attempted":false,"release_approved":false,
                "physical_lock":"NOT_RUN"}));
            2
        }
    }
}

/// Keep a keyed journal open for operator-correlated physical sampling.
///
/// # Safety
/// Same borrowed library/directory/key contract as `ff_journal_probe`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_journal_hold_open(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
) -> i32 {
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result = unsafe {
        match (
            std::ffi::CStr::from_ptr(library).to_str(),
            std::ffi::CStr::from_ptr(directory).to_str(),
        ) {
            (Ok(library), Ok(directory)) => journal::hold_open(
                std::path::Path::new(library),
                std::path::Path::new(directory),
                std::slice::from_raw_parts(key, 32),
            ),
            _ => Err("invalid_path".into()),
        }
    };
    emit_hold(result)
}

#[unsafe(no_mangle)]
pub extern "C" fn ff_journal_hold_sample() -> i32 {
    emit_hold(journal::hold_sample())
}

#[unsafe(no_mangle)]
pub extern "C" fn ff_journal_hold_close() -> i32 {
    emit_hold(journal::hold_close())
}

thread_local! {
    static OWNER: RefCell<Option<owner_ui::OwnerPanel>> = const { RefCell::new(None) };
}

/// # Safety
/// Paths are NUL-terminated UTF-8 strings and `key` points to 32 initialized
/// bytes, all live for this synchronous call. Synthetic fixtures only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_open(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
) -> i32 {
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result = unsafe {
        match (
            std::ffi::CStr::from_ptr(library).to_str(),
            std::ffi::CStr::from_ptr(directory).to_str(),
        ) {
            (Ok(library), Ok(directory)) => owner_ui::OwnerPanel::open_with_key(
                std::path::Path::new(library),
                std::path::Path::new(directory),
                std::slice::from_raw_parts(key, 32),
                create,
            ),
            _ => Err("invalid_path".into()),
        }
    };
    match result {
        Ok(session) => {
            OWNER.with(|slot| *slot.borrow_mut() = Some(session));
            0
        }
        Err(reason) => {
            Report::emit(json!({"kind":"owner_ui","status":"BLOCKED","reason":reason,
                "capture_enabled":false}));
            2
        }
    }
}

/// # Safety
/// `command` and `arg` are NUL-terminated UTF-8 strings live for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_cmd(
    command: *const std::ffi::c_char,
    arg: *const std::ffi::c_char,
) -> i32 {
    if command.is_null() {
        return 2;
    }
    // SAFETY: the native caller owns the strings for the duration of this call.
    let (command, arg) = unsafe {
        let command = std::ffi::CStr::from_ptr(command).to_str().unwrap_or("");
        let arg = if arg.is_null() {
            ""
        } else {
            std::ffi::CStr::from_ptr(arg).to_str().unwrap_or("")
        };
        (command, arg)
    };
    OWNER.with(|slot| match slot.borrow_mut().as_mut() {
        Some(session) => i32::from(session.command(command, arg).is_err()),
        None => 2,
    })
}

/// # Safety
/// `buf` is writable for `cap` bytes for this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_view(buf: *mut u8, cap: usize) -> i32 {
    if buf.is_null() || cap == 0 {
        return -1;
    }
    OWNER.with(|slot| {
        let slot = slot.borrow();
        let Some(session) = slot.as_ref() else {
            return -1;
        };
        let json = zeroize::Zeroizing::new(session.view_json().to_string());
        let bytes = json.as_bytes();
        if bytes.len() >= cap {
            return -1;
        }
        // SAFETY: buf has cap bytes; len < cap.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
            *buf.add(bytes.len()) = 0;
        }
        bytes.len() as i32
    })
}
