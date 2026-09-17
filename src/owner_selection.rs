use std::cell::RefCell;
use std::time::Instant;

use crate::owner::RehearsalConfig;
use crate::runtime::ax::{AxTarget, LiveAx, parse_process_bind};

enum State {
    #[cfg(target_os = "macos")]
    Waiting(crate::runtime::ax::NewWindowEnrollment),
    Ready(AxTarget, LiveAx),
}

struct Selection {
    epoch: u64,
    deadline: Instant,
    seconds: u64,
    state: State,
}

impl Selection {
    fn check(&self, epoch: u64, now: Instant) -> Result<(), &'static str> {
        if self.epoch != epoch {
            return Err("selection_session_changed");
        }
        if now >= self.deadline {
            return Err("selection_timeout");
        }
        Ok(())
    }

    fn consume(self, epoch: u64, now: Instant) -> Result<(RehearsalConfig, LiveAx), &'static str> {
        self.check(epoch, now)?;
        let (target, ax) = match self.state {
            State::Ready(target, ax) => (target, ax),
            #[cfg(target_os = "macos")]
            State::Waiting(_) => return Err("selection_not_ready"),
        };
        ax.validate_target(&target)
            .map_err(|_| "selection_binding_lost")?;
        if Instant::now() >= self.deadline {
            return Err("selection_timeout");
        }
        let bind =
            parse_process_bind(&target.process_instance_id).ok_or("selection_binding_lost")?;
        let config =
            RehearsalConfig::textedit(bind.pid, bind.start_ns, &target.window_token, self.seconds)
                .map_err(|_| "rehearsal_bind_invalid")?;
        Ok((config, ax))
    }
}

thread_local! {
    static PENDING: RefCell<Option<Selection>> = const { RefCell::new(None) };
}

pub(crate) fn cancel() {
    PENDING.with(|slot| {
        slot.borrow_mut().take();
    });
}

fn blocked(reason: &str) -> i32 {
    crate::Report::emit(
        serde_json::json!({"kind":"owner_ax_selection", "status":"BLOCKED",
        "reason":reason, "content_read":false, "journal_open":false, "capture_enabled":false}),
    );
    2
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_select_begin(
    pid: i32,
    start_ns: u64,
    seconds: u64,
    epoch: u64,
) -> i32 {
    cancel();
    if epoch != crate::ff_epoch()
        || !(1..=600).contains(&seconds)
        || crate::OWNER.with(|slot| slot.borrow().is_some())
    {
        return blocked("selection_unavailable");
    }
    let deadline = Instant::now() + std::time::Duration::from_secs(60);
    let waiting = match crate::runtime::ax::NewWindowEnrollment::begin(pid, start_ns) {
        Ok(waiting) => waiting,
        Err(_) => return blocked("selection_binding_unavailable"),
    };
    let selection = Selection {
        epoch,
        deadline,
        seconds,
        state: State::Waiting(waiting),
    };
    if let Err(reason) = selection.check(crate::ff_epoch(), Instant::now()) {
        return blocked(reason);
    }
    PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
    crate::Report::emit(
        serde_json::json!({"kind":"owner_ax_selection", "status":"WAITING_FOR_NEW_WINDOW",
        "selection_limit_seconds":60, "content_read":false, "journal_open":false, "capture_enabled":false}),
    );
    0
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_select_poll(epoch: u64) -> i32 {
    let Some(mut selection) = PENDING.with(|slot| slot.borrow_mut().take()) else {
        return blocked("selection_missing");
    };
    if epoch != crate::ff_epoch() {
        return blocked("selection_session_changed");
    }
    if let Err(reason) = selection.check(epoch, Instant::now()) {
        return blocked(reason);
    }
    match &selection.state {
        State::Waiting(waiting) => match waiting.poll() {
            Ok(Some((target, ax))) => selection.state = State::Ready(target, ax),
            Ok(None) => (),
            Err(_) => return blocked("selection_binding_unavailable_or_ambiguous"),
        },
        State::Ready(target, ax) => {
            if ax.validate_target(target).is_err() {
                return blocked("selection_binding_lost");
            }
        }
    }
    if let Err(reason) = selection.check(crate::ff_epoch(), Instant::now()) {
        return blocked(reason);
    }
    let ready = matches!(selection.state, State::Ready(..));
    PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
    if ready {
        crate::Report::emit(
            serde_json::json!({"kind":"owner_ax_selection", "status":"WINDOW_BOUND",
            "content_read":false, "journal_open":false, "capture_enabled":false}),
        );
    }
    i32::from(!ready)
}

#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_select_cancel() {
    cancel();
}

/// # Safety
/// Paths and the 32-byte key follow `ff_owner_open`'s synchronous borrowed contract.
/// Only a binding prepared in this process and epoch can be consumed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_owner_ax_new_open(
    library: *const std::ffi::c_char,
    directory: *const std::ffi::c_char,
    key: *const u8,
    create: bool,
    epoch: u64,
) -> i32 {
    let Some(selection) = PENDING.with(|slot| slot.borrow_mut().take()) else {
        return blocked("selection_missing");
    };
    if epoch != crate::ff_epoch() {
        return blocked("selection_session_changed");
    }
    let (config, ax) = match selection.consume(epoch, Instant::now()) {
        Ok(binding) => binding,
        Err(reason) => return blocked(reason),
    };
    // SAFETY: the native caller owns the paths and key for this synchronous call.
    unsafe { crate::owner_open(library, directory, key, create, Some((config, Some(ax)))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::ax::{FIRST_SUPPORTED_BUNDLE, app_tree, text_area};
    use std::time::Duration;

    fn ready(deadline: Instant) -> Selection {
        let target = AxTarget {
            bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
            process_instance_id: "74001:1".into(),
            window_token: "ax-session-test".into(),
        };
        let ax = LiveAx::tree(app_tree(
            74001,
            FIRST_SUPPORTED_BUNDLE,
            vec![(target.window_token.clone(), false, text_area("synthetic"))],
        ));
        Selection {
            epoch: 74,
            deadline,
            seconds: 60,
            state: State::Ready(target, ax),
        }
    }

    #[test]
    fn selected_window_requires_current_epoch_deadline_and_process() {
        let now = Instant::now();
        assert_eq!(
            ready(now + Duration::from_secs(60)).consume(75, now).err(),
            Some("selection_session_changed")
        );
        assert_eq!(ready(now).consume(74, now).err(), Some("selection_timeout"));
        let mut selection = ready(now + Duration::from_secs(60));
        match &mut selection.state {
            State::Ready(target, _) => target.process_instance_id = "74002:1".into(),
            #[cfg(target_os = "macos")]
            State::Waiting(_) => unreachable!(),
        }
        assert_eq!(
            selection.consume(74, now).err(),
            Some("selection_binding_lost")
        );
        assert!(
            ready(now + Duration::from_secs(60))
                .consume(74, now)
                .is_ok()
        );
    }

    #[test]
    fn selection_expiry_cancel_and_missing_binding_never_open_a_journal() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("fatfish-selection-denied-{}", std::process::id()));
        assert!(!directory.exists());
        let path = std::ffi::CString::new(directory.to_str().unwrap()).unwrap();
        let library = std::ffi::CString::new("/fatfish/must-not-load.dylib").unwrap();
        for cancel_first in [false, true] {
            let mut selection = ready(Instant::now() - Duration::from_secs(1));
            selection.epoch = crate::ff_epoch();
            PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
            if cancel_first {
                cancel();
            }
            assert_eq!(
                // SAFETY: paths and the synthetic key are live for this call.
                unsafe {
                    ff_owner_ax_new_open(
                        library.as_ptr(),
                        path.as_ptr(),
                        [74u8; 32].as_ptr(),
                        true,
                        crate::ff_epoch(),
                    )
                },
                2
            );
            assert!(PENDING.with(|slot| slot.borrow().is_none()));
            assert!(!directory.exists());
        }
    }

    #[test]
    fn session_event_cancels_selection_and_new_epoch_cannot_reuse_old_binding() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let mut selection = ready(Instant::now() + Duration::from_secs(60));
        selection.epoch = crate::ff_epoch();
        PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
        crate::ff_session_event(3);
        assert!(PENDING.with(|slot| slot.borrow().is_none()));
        let mut stale = ready(Instant::now() + Duration::from_secs(60));
        stale.epoch = crate::ff_epoch().saturating_sub(1);
        PENDING.with(|slot| *slot.borrow_mut() = Some(stale));
        assert_eq!(
            // SAFETY: null inputs are not examined after rejecting a stale selection.
            unsafe {
                ff_owner_ax_new_open(
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    true,
                    crate::ff_epoch(),
                )
            },
            2
        );
        assert!(PENDING.with(|slot| slot.borrow().is_none()));
    }

    #[test]
    fn invalid_open_consumes_ready_binding_without_ambient_fallback() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let mut selection = ready(Instant::now() + Duration::from_secs(60));
        selection.epoch = crate::ff_epoch();
        PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
        assert_eq!(
            // SAFETY: owner_open rejects null paths and key before dereference.
            unsafe {
                ff_owner_ax_new_open(
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    true,
                    crate::ff_epoch(),
                )
            },
            2
        );
        assert!(PENDING.with(|slot| slot.borrow().is_none()));
        assert_eq!(
            // SAFETY: no prepared binding remains, so no input is dereferenced.
            unsafe {
                ff_owner_ax_new_open(
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    true,
                    crate::ff_epoch(),
                )
            },
            2
        );
    }
}
