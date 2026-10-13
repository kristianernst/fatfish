pub mod engine;
pub mod fixtures;
pub mod journal;
pub mod owner;
#[cfg(any(test, target_os = "macos"))]
mod owner_selection;
pub mod owner_ui;
pub mod policy;
pub mod runtime;
pub mod session;
pub mod storage;
pub mod window;
pub mod window_source;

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
#[cfg(test)]
static NATIVE_EPOCH_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Called synchronously on the AppKit main thread. Only integers cross the ABI.
#[unsafe(no_mangle)]
pub extern "C" fn ff_session_event(code: u32) -> u64 {
    let epoch = NATIVE_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
    #[cfg(any(test, target_os = "macos"))]
    owner_selection::cancel();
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
        12 => "owner_rehearsal_blocked",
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

/// Exit code for a refused `library` argument (EX_USAGE).
const LIBRARY_REFUSED: i32 = 64;

/// `library` stays in the C ABI so the Swift probe links unchanged, but SQLCipher
/// is linked into this crate. A non-empty path is refused instead of ignored, so
/// no fail-closed harness case can pass on an ignored input. Callers pass "".
/// Null is left to each function's own null check.
///
/// # Safety
/// A non-null `library` is a live NUL-terminated string for this call.
unsafe fn library_refused(library: *const std::ffi::c_char) -> bool {
    // SAFETY: non-null and NUL-terminated per the ABI; only the first byte is read.
    !library.is_null() && unsafe { *library } != 0
}

fn refuse_library() -> i32 {
    Report::emit(json!({"spike":"SP-03","status":"BLOCKED",
        "reason":"library_argument_unsupported","capture_enabled":false,
        "disk_database_opened":false,"reset_attempted":false}));
    LIBRARY_REFUSED
}

/// `library` must be empty (see `library_refused`); it is decoded with the other
/// paths so a malformed caller fails closed.
unsafe fn decode_paths_and_key<'a>(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
) -> Result<(&'a str, &'a str, &'a [u8]), String> {
    // SAFETY: the caller rejected null and owns these buffers for `'a`.
    unsafe {
        match (
            std::ffi::CStr::from_ptr(library).to_str(),
            std::ffi::CStr::from_ptr(directory).to_str(),
        ) {
            (Ok(library), Ok(directory)) => {
                Ok((library, directory, std::slice::from_raw_parts(key, 32)))
            }
            _ => Err("invalid_path".into()),
        }
    }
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
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    // SAFETY: valid strings and key buffer are guaranteed by the native caller.
    let result = unsafe { decode_paths_and_key(library, directory, key) }
        .and_then(|(_, directory, key)| storage::StorageProbe::exercise(directory, key, create));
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

/// Inspects the linked SQLCipher. `library` must be null or empty; a non-empty
/// path is refused with `LIBRARY_REFUSED`, never inspected.
///
/// # Safety
/// A non-null `library` is a live NUL-terminated string; only its first byte is read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_sqlcipher_inspect(library: *const std::ffi::c_char) -> i32 {
    // SAFETY: forwarded from this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    let result = storage::StorageProbe::inspect_linked();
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
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result =
        unsafe { decode_paths_and_key(library, directory, key) }.and_then(|(_, directory, key)| {
            journal::keyed_probe(std::path::Path::new(directory), key, create)
        });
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
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result = unsafe { decode_paths_and_key(library, directory, key) }
        .and_then(|(_, directory, key)| journal::hold_open(std::path::Path::new(directory), key));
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
    // SAFETY: this function's borrowed path/key contract is forwarded unchanged.
    unsafe { owner_open(library, directory, key, create, None) }
}

/// # Safety
/// Same borrowed path/key contract as `ff_owner_open`; `token` is a live
/// NUL-terminated UTF-8 AXIdentifier. Only synthetic rehearsal content is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_ax_open(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
    pid: i32,
    start_ns: u64,
    token: *const std::ffi::c_char,
    seconds: u64,
) -> i32 {
    // Refuse before decoding the token so a bad token cannot mask the refusal.
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    // SAFETY: the native caller owns the token for this synchronous call.
    let Ok(config) = (unsafe { owner_ax_config(pid, start_ns, token, seconds) }) else {
        return 2;
    };
    // SAFETY: this function's borrowed path/key contract is forwarded unchanged.
    unsafe { owner_open(library, directory, key, create, Some((config, None))) }
}

unsafe fn owner_ax_config(
    pid: i32,
    start_ns: u64,
    token: *const std::ffi::c_char,
    seconds: u64,
) -> Result<owner::RehearsalConfig, String> {
    if token.is_null() {
        return Err("rehearsal_bind_invalid".into());
    }
    // SAFETY: the caller owns a live NUL-terminated UTF-8 string.
    let token = unsafe { std::ffi::CStr::from_ptr(token) }
        .to_str()
        .map_err(|_| "rehearsal_bind_invalid")?;
    owner::RehearsalConfig::textedit(pid, start_ns, token, seconds)
}

#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_discover(pid: i32) -> i32 {
    let mut report = match runtime::ax::discover_textedit(pid) {
        Ok(report) => report,
        Err(error) => json!({"reason":format!("{error:?}")}),
    };
    let available = report["unique_identifiers"]
        .as_array()
        .is_some_and(|ids| !ids.is_empty());
    report["kind"] = json!("owner_ax_discovery");
    report["status"] = json!(if available {
        "IDENTIFIERS_AVAILABLE"
    } else {
        "BLOCKED"
    });
    report["content_read"] = json!(false);
    report["capture_enabled"] = json!(false);
    report["release_approved"] = json!(false);
    Report::emit(report);
    i32::from(!available)
}

/// # Safety
/// `token` is a live NUL-terminated UTF-8 AXIdentifier. This command reads only
/// binding metadata; it does not read AXValue, open a journal, or request trust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_ax_check(
    pid: i32,
    start_ns: u64,
    token: *const std::ffi::c_char,
) -> i32 {
    // SAFETY: the borrowed token contract is forwarded unchanged.
    let result = unsafe { owner_ax_config(pid, start_ns, token, 1) }
        .and_then(|config| config.check_binding());
    Report::emit(json!({"kind":"owner_ax_binding", "bound":result.is_ok(),
        "status":if result.is_ok() {"BOUND"} else {"BLOCKED"},
        "reason":result.as_ref().err(), "content_read":false,
        "capture_enabled":false,"release_approved":false}));
    i32::from(result.is_err())
}

/// The callback runs on the AppKit thread while OWNER is borrowed. It must be
/// side-effect-free: no signals, owner commands, event pumping, or reentrant FFI.
#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_tick(
    epoch: u64,
    native_allowed: Option<extern "C" fn() -> bool>,
) -> i32 {
    let Some(native_allowed) = native_allowed else {
        return 2;
    };
    OWNER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(panel) = slot.as_mut() else { return 2 };
        let report =
            panel.rehearsal_tick(|| ff_epoch() == epoch && native_allowed() && ff_epoch() == epoch);
        let blocked = report["status"] == "BLOCKED";
        if !report.is_null() {
            Report::emit(report);
        }
        i32::from(blocked)
    })
}

unsafe fn owner_open(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
    rehearsal: Option<(owner::RehearsalConfig, Option<runtime::ax::LiveAx>)>,
) -> i32 {
    if library.is_null() || directory.is_null() || key.is_null() {
        return 2;
    }
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { library_refused(library) } {
        return refuse_library();
    }
    // SAFETY: valid borrowed strings and 32-byte key are guaranteed by the caller.
    let result =
        unsafe { decode_paths_and_key(library, directory, key) }.and_then(|(_, directory, key)| {
            let directory = std::path::Path::new(directory);
            match rehearsal {
                Some((config, ax)) => {
                    owner_ui::OwnerPanel::open_rehearsal_with_ax(directory, key, create, config, ax)
                }
                None => owner_ui::OwnerPanel::open_with_key(directory, key, create),
            }
        });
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

#[cfg(test)]
mod library_abi_tests {
    use super::*;
    use std::ffi::CString;

    fn new_directory(name: &str) -> (std::path::PathBuf, CString) {
        let directory = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fatfish-library-abi-{name}-{}", std::process::id()));
        assert!(!directory.exists());
        let path = CString::new(directory.to_str().unwrap()).unwrap();
        (directory, path)
    }

    #[test]
    fn nonempty_library_is_refused_before_any_store_is_touched() {
        let system = CString::new("/usr/lib/libsqlite3.dylib").unwrap();
        let key = [70u8; 32];
        // SAFETY: every path and the synthetic key are live for each call.
        unsafe {
            assert_eq!(ff_sqlcipher_inspect(system.as_ptr()), LIBRARY_REFUSED);
            for (name, open) in [
                (
                    "storage",
                    ff_storage_probe as unsafe extern "C" fn(_, _, _, _) -> i32,
                ),
                ("journal", ff_journal_probe),
                ("owner", ff_owner_open),
            ] {
                let (directory, path) = new_directory(name);
                assert_eq!(
                    open(system.as_ptr(), path.as_ptr(), key.as_ptr(), true),
                    LIBRARY_REFUSED,
                    "{name}"
                );
                assert!(!directory.exists(), "{name} touched the store");
            }
            let (directory, path) = new_directory("hold");
            assert_eq!(
                ff_journal_hold_open(system.as_ptr(), path.as_ptr(), key.as_ptr()),
                LIBRARY_REFUSED
            );
            assert!(!directory.exists());
        }
        assert!(OWNER.with(|slot| slot.borrow().is_none()));
    }

    #[test]
    fn nonempty_library_is_refused_before_the_ax_token_is_decoded() {
        let system = CString::new("/usr/lib/libsqlite3.dylib").unwrap();
        let empty = CString::new("").unwrap();
        let bad_token = CString::new("").unwrap();
        let key = [71u8; 32];
        let (directory, path) = new_directory("owner-ax");
        // SAFETY: every string and the synthetic key are live for each call;
        // the null token is never dereferenced.
        unsafe {
            for token in [bad_token.as_ptr(), std::ptr::null()] {
                assert_eq!(
                    ff_owner_ax_open(
                        system.as_ptr(),
                        path.as_ptr(),
                        key.as_ptr(),
                        true,
                        0,
                        0,
                        token,
                        0
                    ),
                    LIBRARY_REFUSED
                );
                // The same bad token with an empty library still fails on the token.
                assert_eq!(
                    ff_owner_ax_open(
                        empty.as_ptr(),
                        path.as_ptr(),
                        key.as_ptr(),
                        true,
                        0,
                        0,
                        token,
                        0
                    ),
                    2
                );
            }
        }
        assert!(!directory.exists());
        assert!(OWNER.with(|slot| slot.borrow().is_none()));
    }

    #[test]
    fn empty_or_null_library_uses_the_linked_build() {
        let empty = CString::new("").unwrap();
        // SAFETY: the empty string is live; null is never dereferenced.
        unsafe {
            assert_eq!(ff_sqlcipher_inspect(empty.as_ptr()), 0);
            assert_eq!(ff_sqlcipher_inspect(std::ptr::null()), 0);
        }
        let (directory, path) = new_directory("storage-empty");
        let _cleanup = storage::host::TempDir(directory.clone());
        // SAFETY: the paths and the synthetic key are live for this call.
        let status =
            unsafe { ff_storage_probe(empty.as_ptr(), path.as_ptr(), [71u8; 32].as_ptr(), true) };
        assert_eq!(status, 0);
    }
}
