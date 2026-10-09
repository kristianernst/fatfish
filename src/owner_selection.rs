use std::cell::RefCell;
use std::time::Instant;

use crate::owner::RehearsalConfig;
use crate::runtime::ax::{AxTarget, BoundAcquireError, LiveAx, parse_process_bind};

#[cfg(test)]
type WindowPoll = dyn Fn() -> Result<Option<(AxTarget, LiveAx)>, BoundAcquireError>;

enum State {
    #[cfg(target_os = "macos")]
    Waiting(crate::runtime::ax::NewWindowEnrollment),
    #[cfg(test)]
    ScriptedWaiting(Box<WindowPoll>),
    Ready(AxTarget, Box<LiveAx>),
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
            State::Ready(target, ax) => (target, *ax),
            #[cfg(target_os = "macos")]
            State::Waiting(_) => return Err("selection_not_ready"),
            #[cfg(test)]
            State::ScriptedWaiting(_) => return Err("selection_not_ready"),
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

#[unsafe(no_mangle)]
pub extern "C" fn ff_owner_ax_select_poll(epoch: u64) -> i32 {
    poll(epoch, Instant::now)
}

fn poll(epoch: u64, now: impl Fn() -> Instant) -> i32 {
    let Some(mut selection) = PENDING.with(|slot| slot.borrow_mut().take()) else {
        return blocked("selection_missing");
    };
    if epoch != crate::ff_epoch() {
        return blocked("selection_session_changed");
    }
    if let Err(reason) = selection.check(epoch, now()) {
        return blocked(reason);
    }
    let attempt = match &selection.state {
        #[cfg(target_os = "macos")]
        State::Waiting(waiting) => Some(waiting.poll()),
        #[cfg(test)]
        State::ScriptedWaiting(attempt) => Some(attempt()),
        State::Ready(target, ax) => {
            if ax.validate_target(target).is_err() {
                return blocked("selection_binding_lost");
            }
            None
        }
    };
    match attempt {
        Some(Ok(Some((target, ax)))) => selection.state = State::Ready(target, Box::new(ax)),
        // Retry only complete, unbound attempts against the original baseline.
        Some(Ok(None) | Err(BoundAcquireError::Timeout)) | None => (),
        Some(Err(_)) => return blocked("selection_binding_unavailable_or_ambiguous"),
    }
    if let Err(reason) = selection.check(crate::ff_epoch(), now()) {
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
    // Checked before the selection is touched, so no AX query runs for a bad call.
    // An invalid call still burns the binding; a refused library leaves it pending.
    if library.is_null() || directory.is_null() || key.is_null() {
        cancel();
        return 2;
    }
    // SAFETY: non-null, NUL-terminated per this function's contract.
    if unsafe { crate::library_refused(library) } {
        return crate::refuse_library();
    }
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
    use std::cell::Cell;
    use std::rc::Rc;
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
            state: State::Ready(target, Box::new(ax)),
        }
    }

    fn waiting(
        deadline: Instant,
        attempt: impl Fn() -> Result<Option<(AxTarget, LiveAx)>, BoundAcquireError> + 'static,
    ) {
        PENDING.with(|slot| {
            *slot.borrow_mut() = Some(Selection {
                epoch: crate::ff_epoch(),
                deadline,
                seconds: 60,
                state: State::ScriptedWaiting(Box::new(attempt)),
            });
        });
    }

    fn assert_open_denied_without_journal(name: &str) {
        let directory =
            std::env::temp_dir().join(format!("fatfish-selection-{name}-{}", std::process::id()));
        assert!(!directory.exists());
        let path = std::ffi::CString::new(directory.to_str().unwrap()).unwrap();
        let library = std::ffi::CString::new("").unwrap();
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

    #[test]
    fn waiting_timeout_preserves_baseline_deadline_and_epoch_until_binding() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let epoch = crate::ff_epoch();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(60);
        let calls = Rc::new(Cell::new(0));
        let attempt_calls = calls.clone();
        let baseline = Rc::new(vec![1, 2]);
        let held_baseline = Rc::downgrade(&baseline);
        waiting(deadline, move || {
            assert_eq!(*baseline, [1, 2]);
            let call = attempt_calls.get() + 1;
            attempt_calls.set(call);
            match call {
                1 => Err(BoundAcquireError::Timeout),
                2 => Ok(None),
                3 => match ready(deadline).state {
                    State::Ready(target, ax) => Ok(Some((target, *ax))),
                    _ => unreachable!(),
                },
                _ => panic!("binding must not retry selection"),
            }
        });
        for _ in 0..2 {
            assert_eq!(poll(epoch, || now), 1);
            PENDING.with(|slot| {
                let pending = slot.borrow();
                let selection = pending.as_ref().unwrap();
                assert_eq!(selection.epoch, epoch);
                assert_eq!(selection.deadline, deadline);
                assert!(matches!(selection.state, State::ScriptedWaiting(_)));
            });
            assert!(held_baseline.upgrade().is_some());
        }
        assert_eq!(ff_owner_ax_select_poll(epoch), 0);
        assert_eq!(ff_owner_ax_select_poll(epoch), 0);
        assert_eq!(calls.get(), 3);
        assert!(held_baseline.upgrade().is_none());
        PENDING.with(|slot| {
            let selection = slot.borrow_mut().take().unwrap();
            let (_, ax) = selection.consume(epoch, now).unwrap();
            assert_eq!(ax.acquire_count(), 0);
        });
    }

    #[test]
    fn waiting_timeout_does_not_permit_journal_open() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        waiting(Instant::now() + Duration::from_secs(60), || {
            Err(BoundAcquireError::Timeout)
        });
        assert_eq!(ff_owner_ax_select_poll(crate::ff_epoch()), 1);
        assert_open_denied_without_journal("retry-unbound");
    }

    #[test]
    fn timed_out_attempt_is_discarded_on_original_deadline_or_session_change() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        for change_session in [false, true] {
            let epoch = crate::ff_epoch();
            let now = Instant::now();
            let deadline = now + Duration::from_secs(60);
            let clock = Rc::new(Cell::new(now));
            let attempt_clock = clock.clone();
            let calls = Rc::new(Cell::new(0));
            let attempt_calls = calls.clone();
            waiting(deadline, move || {
                attempt_calls.set(attempt_calls.get() + 1);
                if change_session {
                    crate::ff_session_event(8);
                } else {
                    attempt_clock.set(deadline);
                }
                Err(BoundAcquireError::Timeout)
            });
            assert_eq!(poll(epoch, || clock.get()), 2);
            assert_eq!(calls.get(), 1);
            assert!(PENDING.with(|slot| slot.borrow().is_none()));
            assert_eq!(ff_owner_ax_select_poll(crate::ff_epoch()), 2);
            assert_open_denied_without_journal("retry-invalidated");
        }
    }

    #[test]
    fn non_timeout_selection_errors_and_lost_ready_binding_are_terminal() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        for error in [
            BoundAcquireError::UncertainAttribution,
            BoundAcquireError::TargetMissing,
            BoundAcquireError::Untrusted,
            BoundAcquireError::CircuitOpen,
            BoundAcquireError::Busy,
            BoundAcquireError::PlatformUnavailable,
            BoundAcquireError::SecureOnly,
            BoundAcquireError::Empty,
        ] {
            waiting(Instant::now() + Duration::from_secs(60), move || Err(error));
            assert_eq!(ff_owner_ax_select_poll(crate::ff_epoch()), 2);
            assert!(PENDING.with(|slot| slot.borrow().is_none()));
        }
        let mut selection = ready(Instant::now() + Duration::from_secs(60));
        selection.epoch = crate::ff_epoch();
        match &mut selection.state {
            State::Ready(target, _) => target.process_instance_id = "74002:1".into(),
            _ => unreachable!(),
        }
        PENDING.with(|slot| *slot.borrow_mut() = Some(selection));
        assert_eq!(ff_owner_ax_select_poll(crate::ff_epoch()), 2);
        assert_open_denied_without_journal("retry-terminal");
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
            State::ScriptedWaiting(_) => unreachable!(),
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
        let library = std::ffi::CString::new("").unwrap();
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
    fn nonempty_library_is_refused_before_the_selection_is_consumed() {
        let _epoch_guard = crate::NATIVE_EPOCH_TEST_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("fatfish-selection-library-{}", std::process::id()));
        assert!(!directory.exists());
        let path = std::ffi::CString::new(directory.to_str().unwrap()).unwrap();
        let library = std::ffi::CString::new("/usr/lib/libsqlite3.dylib").unwrap();
        let open = || {
            // SAFETY: paths and the synthetic key are live for this call.
            unsafe {
                ff_owner_ax_new_open(
                    library.as_ptr(),
                    path.as_ptr(),
                    [74u8; 32].as_ptr(),
                    true,
                    crate::ff_epoch(),
                )
            }
        };
        cancel();
        assert_eq!(open(), crate::LIBRARY_REFUSED, "absent selection");
        // A stale selection would otherwise be consumed and reported as BLOCKED (2).
        let mut stale = ready(Instant::now() - Duration::from_secs(1));
        stale.epoch = crate::ff_epoch();
        PENDING.with(|slot| *slot.borrow_mut() = Some(stale));
        assert_eq!(open(), crate::LIBRARY_REFUSED, "stale selection");
        PENDING.with(|slot| {
            let pending = slot.borrow();
            let selection = pending.as_ref().expect("selection left pending");
            assert_eq!(selection.epoch, crate::ff_epoch());
            assert!(matches!(selection.state, State::Ready(..)));
        });
        cancel();
        assert!(!directory.exists());
        assert!(crate::OWNER.with(|slot| slot.borrow().is_none()));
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
