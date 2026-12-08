//! Bounded explicit human-started work capture sessions (`fatfish session start|stop|status`).
//!
//! State lives in `<onboard_root>/session-state.json` (`0600` inside `0700` sibling dir) —
//! NEVER inside `fatfish/` or `fatfish/agents/`. Hard cap: `2h` (`7200 s`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    ensure_private_dir, now_wall_ms, read_private_file_nofollow, verify_private_dir,
    verify_private_file,
};
use crate::storage::host::{fill_random, random_uuid};

pub const DEFAULT_SESSION_DURATION_SECS: u64 = 30 * 60;
pub const MAX_SESSION_DURATION_SECS: u64 = 2 * 3600; // Hard 2h cap.

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedSessionState {
    pub session_id: String,
    pub active: bool,
    pub paused: bool,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_mono_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub duration_secs: u64,
    pub allow_apps: Vec<String>,
    pub stopped_at_ms: Option<i64>,
    pub auto_paused_reason: Option<String>,
}

/// System monotonic clock in milliseconds since an arbitrary fixed boot epoch (never jumps
/// backward on NTP or manual wall-clock changes).
pub fn now_mono_ms() -> Option<i64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid aligned pointer to `libc::timespec`.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return None;
    }
    let sec_ms = (ts.tv_sec as i64).checked_mul(1_000)?;
    let nsec_ms = (ts.tv_nsec as i64) / 1_000_000;
    sec_ms.checked_add(nsec_ms)
}

/// Computes remaining active time in milliseconds, enforcing both wall-clock expiry and the
/// monotonic hard 2h cap so backward wall-clock jumps can never extend a session.
pub fn session_remaining_ms(
    state: &BoundedSessionState,
    now_wall: i64,
    now_mono: Option<i64>,
) -> i64 {
    if !state.active {
        return 0;
    }
    let cap_secs = state.duration_secs.min(MAX_SESSION_DURATION_SECS);
    let cap_ms = (cap_secs as i64).saturating_mul(1_000);
    if cap_ms <= 0 {
        return 0;
    }
    let wall_deadline = state
        .expires_at_ms
        .min(state.started_at_ms.saturating_add(cap_ms));
    let mut rem = wall_deadline.saturating_sub(now_wall);
    if rem <= 0 {
        return 0;
    }
    rem = rem.min(cap_ms);
    if let (Some(start_mono), Some(cur_mono)) = (state.started_mono_ms, now_mono) {
        if cur_mono < start_mono {
            // Monotonic counter reset (machine reboot): session is expired.
            return 0;
        }
        let mono_elapsed = cur_mono.saturating_sub(start_mono);
        let mono_rem = cap_ms.saturating_sub(mono_elapsed);
        rem = rem.min(mono_rem);
    }
    rem.max(0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionStatusView {
    pub active: bool,
    pub paused: bool,
    pub expired: bool,
    pub session_id: Option<String>,
    pub duration_secs: u64,
    pub remaining_secs: u64,
    pub allow_apps: Vec<String>,
    pub auto_paused_reason: Option<String>,
}

/// Parses a human duration string (`30m`, `1h`, `2h`, `90s`, `1h30m`, or bare seconds)
/// enforcing `1..=7200` seconds (hard 2h cap).
pub fn parse_duration_secs(spec: &str) -> Result<u64, String> {
    let s = spec.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("invalid_duration".into());
    }
    if let Ok(secs) = s.parse::<u64>() {
        return validate_duration_secs(secs);
    }
    let mut total = 0u64;
    let mut num = 0u64;
    let mut saw_digit = false;
    let mut saw_unit = false;
    for ch in s.chars() {
        if let Some(d) = ch.to_digit(10) {
            num = num
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(d)))
                .ok_or("duration_overflow")?;
            saw_digit = true;
        } else {
            if !saw_digit {
                return Err("invalid_duration".into());
            }
            let mult = match ch {
                's' => 1u64,
                'm' => 60,
                'h' => 3600,
                _ => return Err("invalid_duration".into()),
            };
            total = total
                .checked_add(num.checked_mul(mult).ok_or("duration_overflow")?)
                .ok_or("duration_overflow")?;
            num = 0;
            saw_digit = false;
            saw_unit = true;
        }
    }
    if saw_digit || !saw_unit {
        return Err("invalid_duration".into());
    }
    validate_duration_secs(total)
}

fn validate_duration_secs(secs: u64) -> Result<u64, String> {
    if secs == 0 || secs > MAX_SESSION_DURATION_SECS {
        return Err("duration_exceeds_2h_cap".into());
    }
    Ok(secs)
}

fn state_path(onboard_root: &Path) -> Result<PathBuf, String> {
    let root = super::canonical_parent_join(onboard_root)?;
    Ok(root.join("session-state.json"))
}

pub fn load_state(onboard_root: &Path) -> Result<Option<BoundedSessionState>, String> {
    let path = state_path(onboard_root)?;
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("session_state_unreadable".into()),
        Ok(_) => {}
    }
    verify_private_dir(path.parent().ok_or("invalid_path")?)?;
    let bytes = read_private_file_nofollow(&path, 64 * 1024)?;
    let state: BoundedSessionState =
        serde_json::from_slice(&bytes).map_err(|_| "session_state_corrupt")?;
    Ok(Some(state))
}

fn save_state(onboard_root: &Path, state: &BoundedSessionState) -> Result<(), String> {
    let root = ensure_private_dir(onboard_root)?;
    let dest = root.join("session-state.json");
    let encoded = serde_json::to_vec_pretty(state).map_err(|_| "session_state_encode_failed")?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce)?;
    let tmp = root.join(format!(
        ".session-state.{}.{}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| "session_state_write_failed")?;
    let wrote = file.write_all(&encoded).and_then(|()| file.sync_all());
    drop(file);
    if wrote.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("session_state_write_failed".into());
    }
    if fs::rename(&tmp, &dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("session_state_write_failed".into());
    }
    Ok(())
}

/// Starts a bounded explicit capture session (`<= 2h` cap). Never runs automatically.
pub fn start_session(
    onboard_root: &Path,
    duration_secs: u64,
    allow_apps: Vec<String>,
    now_ms: Option<i64>,
) -> Result<BoundedSessionState, String> {
    let duration_secs = validate_duration_secs(duration_secs)?;
    let (now, mono) = match now_ms {
        Some(t) => (t, None),
        None => (now_wall_ms(), now_mono_ms()),
    };
    if let Some(existing) = load_state(onboard_root)?
        && existing.active
        && session_remaining_ms(&existing, now, mono) > 0
    {
        return Err("session_already_active".into());
    }
    let mut cleaned_apps: Vec<String> = allow_apps
        .into_iter()
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty())
        .collect();
    cleaned_apps.sort();
    cleaned_apps.dedup();
    let state = BoundedSessionState {
        session_id: random_uuid()?,
        active: true,
        paused: false,
        started_at_ms: now,
        started_mono_ms: mono,
        expires_at_ms: now.saturating_add((duration_secs as i64) * 1000),
        duration_secs,
        allow_apps: cleaned_apps,
        stopped_at_ms: None,
        auto_paused_reason: None,
    };
    save_state(onboard_root, &state)?;
    Ok(state)
}

/// Stops any active bounded session immediately, and clears a corrupt `session-state.json`
/// so recovery never requires manual file deletion.
pub fn stop_session(
    onboard_root: &Path,
    now_ms: Option<i64>,
) -> Result<Option<BoundedSessionState>, String> {
    let mut state = match load_state(onboard_root) {
        Ok(Some(s)) => s,
        Ok(None) => return Ok(None),
        Err(ref e) if e == "session_state_corrupt" => {
            let path = state_path(onboard_root)?;
            verify_private_dir(path.parent().ok_or("invalid_path")?)?;
            verify_private_file(&path)?;
            fs::remove_file(&path).map_err(|_| "session_state_write_failed")?;
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let now = now_ms.unwrap_or_else(now_wall_ms);
    if state.active {
        state.active = false;
        state.paused = false;
        state.stopped_at_ms = Some(now);
        save_state(onboard_root, &state)?;
    }
    Ok(Some(state))
}

/// Checks current bounded session status strictly read-only, enforcing the hard 2h cap
/// monotonically without mutating disk.
pub fn status_session(
    onboard_root: &Path,
    now_ms: Option<i64>,
) -> Result<SessionStatusView, String> {
    let Some(state) = load_state(onboard_root)? else {
        return Ok(SessionStatusView {
            active: false,
            paused: false,
            expired: false,
            session_id: None,
            duration_secs: 0,
            remaining_secs: 0,
            allow_apps: Vec::new(),
            auto_paused_reason: None,
        });
    };
    let (now, mono) = match now_ms {
        Some(t) => (t, None),
        None => (now_wall_ms(), now_mono_ms()),
    };
    let rem_ms = session_remaining_ms(&state, now, mono);
    let (active, paused, expired, auto_paused_reason, remaining_secs) = if state.active {
        if rem_ms == 0 {
            (false, false, true, Some("expired".to_owned()), 0)
        } else {
            let cap_secs = state.duration_secs.min(MAX_SESSION_DURATION_SECS);
            let rem_secs = (rem_ms as u64).div_ceil(1000).min(cap_secs);
            (
                true,
                state.paused,
                false,
                state.auto_paused_reason,
                rem_secs,
            )
        }
    } else {
        let was_expired = state.auto_paused_reason.as_deref() == Some("expired");
        (false, false, was_expired, state.auto_paused_reason, 0)
    };
    Ok(SessionStatusView {
        active,
        paused,
        expired,
        session_id: Some(state.session_id),
        duration_secs: state.duration_secs,
        remaining_secs,
        allow_apps: state.allow_apps,
        auto_paused_reason,
    })
}

/// Returns true iff `app` is permitted by the active session's `--allow-apps` list.
/// When `allow_apps` is empty, all non-denylisted apps are permitted while active & unpaused.
pub fn app_allowed(state: &BoundedSessionState, app: &str, now_ms: i64) -> bool {
    app_allowed_with_mono(state, app, now_ms, None)
}

/// Monotonic-aware variant of [`app_allowed`] enforcing both wall and monotonic deadlines.
pub fn app_allowed_with_mono(
    state: &BoundedSessionState,
    app: &str,
    now_wall: i64,
    now_mono: Option<i64>,
) -> bool {
    if !state.active || state.paused || session_remaining_ms(state, now_wall, now_mono) == 0 {
        return false;
    }
    if state.allow_apps.is_empty() {
        return true;
    }
    let needle = app.trim().to_ascii_lowercase();
    state
        .allow_apps
        .iter()
        .any(|a| a.to_ascii_lowercase() == needle)
}
