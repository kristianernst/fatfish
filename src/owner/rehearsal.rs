#[cfg(target_os = "macos")]
use std::time::Instant;

use super::*;
use crate::policy::clock::Clock;
use crate::runtime::ax::{AxTarget, BoundAcquireError, FIRST_SUPPORTED_BUNDLE, LiveAx};

pub(super) enum OwnerClock {
    Fixture,
    #[cfg(target_os = "macos")]
    Monotonic(Instant),
    #[cfg(test)]
    Test(std::sync::Arc<crate::policy::clock::ManualClock>),
}

impl Clock for OwnerClock {
    fn monotonic_ns(&self) -> u64 {
        match self {
            Self::Fixture => 0,
            #[cfg(target_os = "macos")]
            Self::Monotonic(start) => start.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            #[cfg(test)]
            Self::Test(clock) => clock.monotonic_ns(),
        }
    }
}

#[derive(Clone)]
pub struct RehearsalConfig {
    pub(super) target: AxTarget,
    pub(super) seconds: u64,
}

impl RehearsalConfig {
    pub fn textedit(pid: i32, start_ns: u64, token: &str, seconds: u64) -> Result<Self, String> {
        if pid <= 0
            || start_ns == 0
            || token.is_empty()
            || token.len() > 4096
            || token.contains('\0')
            || !(1..=600).contains(&seconds)
        {
            return Err("rehearsal_bind_invalid".into());
        }
        Ok(Self {
            target: AxTarget {
                bundle_id: FIRST_SUPPORTED_BUNDLE.into(),
                process_instance_id: format!("{pid}:{start_ns}"),
                window_token: token.into(),
            },
            seconds,
        })
    }

    pub fn check_binding(&self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            LiveAx::macos()
                .validate_target(&self.target)
                .map_err(|_| "rehearsal_binding_unavailable".into())
        }
        #[cfg(not(target_os = "macos"))]
        Err("rehearsal_platform_unavailable".into())
    }

    pub(super) fn source(&self) -> Result<SourceId, String> {
        let digest = Sha256::digest(
            serde_json::to_vec(&json!([
                self.target.bundle_id,
                self.target.process_instance_id,
                self.target.window_token
            ]))
            .map_err(|_| "rehearsal_bind_invalid")?,
        );
        SourceId::parse(&format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4{:03x}-8{:03x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5],
            u16::from_be_bytes([digest[6], digest[7]]) & 0xfff,
            u16::from_be_bytes([digest[8], digest[9]]) & 0xfff,
            digest[10], digest[11], digest[12], digest[13], digest[14], digest[15]
        )).map_err(|_| "rehearsal_bind_invalid".into())
    }

    fn policy(&self) -> String {
        json!({
            "schema_version": 1, "capture_enabled": true,
            "grants": [{"id": "owner-textedit-rehearsal", "workspace_id": WORKSPACE,
                "selector": {"kind": "native_window", "bundle_id": FIRST_SUPPORTED_BUNDLE,
                    "window_token": self.target.window_token}, "text": true}],
            "denies": []
        })
        .to_string()
    }

    pub(super) fn granted(&self, policy: &str) -> bool {
        let Ok(value) = serde_json::from_str::<Value>(policy) else {
            return false;
        };
        value == serde_json::from_str::<Value>(&self.policy()).unwrap_or(Value::Null)
    }
}

pub(super) struct Rehearsal {
    pub(super) config: RehearsalConfig,
    ax: LiveAx,
    samples: u64,
    committed: u64,
    max_sample_ns: u64,
}

impl OwnerControls {
    pub fn open_rehearsal(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
    ) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            Self::open_rehearsal_with_ax(library, directory, key, create, config, LiveAx::macos())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (library, directory, key, create, config);
            Err("rehearsal_platform_unavailable".into())
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn open_rehearsal_with_ax(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
        ax: LiveAx,
    ) -> Result<Self, String> {
        ax.validate_target(&config.target)
            .map_err(|_| "rehearsal_binding_unavailable")?;
        let cipher = VerifiedCipher::load(library)?;
        // Loading the cipher may take time; check again before opening a journal.
        ax.validate_target(&config.target)
            .map_err(|_| "rehearsal_binding_unavailable")?;
        Self::rehearsal_with(
            &cipher,
            directory,
            key,
            create,
            config,
            ax,
            OwnerClock::Monotonic(Instant::now()),
        )
    }

    #[cfg(any(target_os = "macos", test))]
    fn rehearsal_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
        ax: LiveAx,
        clock: OwnerClock,
    ) -> Result<Self, String> {
        let journal = Journal::open_with(cipher, directory, key, create)?;
        Self::from_journal(
            journal,
            clock,
            Some(Rehearsal {
                config,
                ax,
                samples: 0,
                committed: 0,
                max_sample_ns: 0,
            }),
        )
    }

    pub fn is_rehearsal(&self) -> bool {
        self.rehearsal.is_some()
    }

    pub(crate) fn enroll_configured(&mut self) -> Result<OwnerSnapshot, String> {
        match &self.rehearsal {
            Some(rehearsal) => self.enroll_identity(
                rehearsal.config.source()?,
                rehearsal.config.target.identity(),
                &rehearsal.config.policy(),
            ),
            None => self.enroll(BUNDLE_DEFAULT),
        }
    }

    pub(crate) fn check_deadline(&self) -> Result<(), String> {
        if self
            .rehearsal
            .as_ref()
            .is_some_and(|r| self.runtime.gate().now_ns() >= r.config.seconds * 1_000_000_000)
        {
            Err("rehearsal_deadline".into())
        } else {
            Ok(())
        }
    }

    pub(crate) fn rehearsal_tick(
        &mut self,
        mut native_allowed: impl FnMut() -> bool,
    ) -> Result<(), String> {
        self.require_open()?;
        if !self.is_rehearsal() {
            return Err("rehearsal_disabled".into());
        }
        self.check_deadline()?;
        if !native_allowed() {
            return Err("rehearsal_authority_lost".into());
        }
        if self.recording().confirmed != Confirmed::Running {
            self.rehearsal_binding()?;
            return Ok(());
        }
        let start = self.runtime.gate().now_ns();
        let result = self.rehearsal_sample(&mut native_allowed);
        let elapsed = self.runtime.gate().now_ns().saturating_sub(start);
        if let Some(rehearsal) = self.rehearsal.as_mut() {
            rehearsal.samples += 1;
            rehearsal.max_sample_ns = rehearsal.max_sample_ns.max(elapsed);
        }
        result
    }

    fn rehearsal_sample(
        &mut self,
        native_allowed: &mut impl FnMut() -> bool,
    ) -> Result<(), String> {
        let rehearsal = self.rehearsal.as_mut().ok_or("rehearsal_disabled")?;
        let now = self.runtime.gate().now_ns();
        let mut acquire_error = None;
        let outcome = self
            .runtime
            .capture_authorized(&self.source, &self.identity, || {
                rehearsal
                    .ax
                    .acquire(&rehearsal.config.target, now)
                    .inspect_err(|error| acquire_error = Some(*error))
            });
        if matches!(
            acquire_error,
            Some(
                BoundAcquireError::TargetMissing
                    | BoundAcquireError::UncertainAttribution
                    | BoundAcquireError::Untrusted
                    | BoundAcquireError::PlatformUnavailable
                    | BoundAcquireError::Excluded(_)
            )
        ) {
            return Err("rehearsal_binding_lost".into());
        }
        self.check_deadline()?;
        let CaptureOutcome::Accepted(id) = outcome else {
            return match outcome {
                CaptureOutcome::WriteFailed(id) => self.discard_write_failed(id),
                CaptureOutcome::Submitted(_) => Err("rehearsal_unexpected_commit".into()),
                _ => Ok(()),
            };
        };
        // This check reads metadata only. Native session/key/permission checks
        // follow it, because AX may have blocked the AppKit event queue.
        self.rehearsal_binding()?;
        if !native_allowed() {
            return Err("rehearsal_authority_lost".into());
        }
        self.check_deadline()?;
        match self.runtime.complete_accepted(&id) {
            CaptureOutcome::Submitted(_) => {
                self.rehearsal
                    .as_mut()
                    .ok_or("rehearsal_disabled")?
                    .committed += 1;
                Ok(())
            }
            CaptureOutcome::WriteFailed(id) => self.discard_write_failed(id),
            _ => Err("rehearsal_commit_denied".into()),
        }
    }

    fn rehearsal_binding(&self) -> Result<(), String> {
        let rehearsal = self.rehearsal.as_ref().ok_or("rehearsal_disabled")?;
        rehearsal
            .ax
            .validate_target(&rehearsal.config.target)
            .map_err(|_| "rehearsal_binding_lost".into())
    }

    pub(crate) fn rehearsal_report(&self) -> Value {
        let Some(rehearsal) = &self.rehearsal else {
            return Value::Null;
        };
        let accounts = self.runtime.accounts();
        json!({
            "kind": "owner_ax_rehearsal",
            "live_ax": rehearsal.ax.is_macos(), "live_screencapture": false,
            "capture_enabled": rehearsal.ax.is_macos() && accounts.acquired > 0,
            "release_approved": false, "duration_limit_seconds": rehearsal.config.seconds,
            "elapsed_monotonic_ns": self.runtime.gate().now_ns(),
            "samples": rehearsal.samples, "committed": rehearsal.committed,
            "max_sample_ns": rehearsal.max_sample_ns, "acquired": accounts.acquired,
            "denied": accounts.denied, "discarded": accounts.discarded,
            "queued": accounts.queued, "in_flight": accounts.in_flight,
            "reserved_bytes": accounts.reserved_bytes,
            "max_candidate_bytes": crate::runtime::MAX_CANDIDATE_BYTES,
            "max_text_in_flight": crate::runtime::MAX_TEXT_IN_FLIGHT
        })
    }

    #[cfg(test)]
    pub(crate) fn synthetic_rehearsal(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
        config: RehearsalConfig,
        tree: crate::runtime::ax::AxNode,
        clock: std::sync::Arc<crate::policy::clock::ManualClock>,
    ) -> Result<Self, String> {
        Self::rehearsal_with(
            cipher,
            directory,
            key,
            create,
            config,
            LiveAx::tree(tree),
            OwnerClock::Test(clock),
        )
    }

    #[cfg(test)]
    pub(crate) fn replace_rehearsal_tree(&mut self, tree: crate::runtime::ax::AxNode) {
        if let Some(rehearsal) = self.rehearsal.as_mut() {
            rehearsal.ax.replace_tree(tree);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::clock::ManualClock;
    use crate::runtime::ax::{app_tree, text_area};
    use crate::storage::host::TempDir;
    use std::sync::Arc;

    fn session(name: &str, clock: Arc<ManualClock>) -> (OwnerControls, TempDir) {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "fatfish-bra73-policy-{name}-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&directory);
        let config = RehearsalConfig::textedit(73001, 1, "w1", 1).unwrap();
        let tree = app_tree(
            73001,
            FIRST_SUPPORTED_BUNDLE,
            vec![("w1".into(), true, text_area("bra73writerboundary"))],
        );
        let mut controls = OwnerControls::synthetic_rehearsal(
            &cipher, &directory, &[73; 32], true, config, tree, clock,
        )
        .unwrap();
        controls.enroll_configured().unwrap();
        controls.start().unwrap();
        (controls, TempDir(directory))
    }

    #[test]
    fn rehearsal_writer_rechecks_deadline_after_acceptance_and_cannot_extend_it() {
        let clock = Arc::new(ManualClock::new(0));
        let (mut controls, _cleanup) = session("deadline", clock.clone());
        let rehearsal = controls.rehearsal.as_mut().unwrap();
        let CaptureOutcome::Accepted(id) =
            controls
                .runtime
                .capture_authorized(&controls.source, &controls.identity, || {
                    rehearsal.ax.acquire(&rehearsal.config.target, 0)
                })
        else {
            panic!("expected pending acquisition")
        };
        clock.advance(1_000_000_000);
        assert!(matches!(
            controls.runtime.complete_accepted(&id),
            CaptureOutcome::Gap(crate::policy::ids::GapReason::SessionUnverified)
        ));
        assert_eq!(
            controls
                .runtime
                .sink()
                .inspect(&controls.workspace)
                .unwrap()
                .observations,
            0
        );
        controls.runtime.begin_pause();
        assert!(matches!(
            controls.runtime.poll_pause(),
            PausePoll::Acknowledged { .. }
        ));
        controls
            .runtime
            .gate_mut()
            .restrict_session_deadline(600_000_000_000);
        controls.runtime.gate_mut().verify_session();
        assert_eq!(
            controls.runtime.resume(),
            Err(DenyReason::SessionUnverified)
        );
        assert!(!controls.runtime.gate().session_verified());
    }

    #[test]
    fn rehearsal_policy_denies_neighbor_browser_and_terminal_before_acquire() {
        let (mut controls, _cleanup) = session("scope", Arc::new(ManualClock::new(0)));
        for (bundle, window, expected) in [
            (FIRST_SUPPORTED_BUNDLE, "w2", DenyReason::NoGrant),
            ("com.google.Chrome", "w1", DenyReason::AdapterRouting),
            ("com.apple.Terminal", "w1", DenyReason::HardExcluded),
        ] {
            let identity = SourceIdentity::Native {
                bundle_id: bundle.into(),
                process_instance_id: "73001:1".into(),
                window_token: window.into(),
            };
            assert!(
                matches!(controls.runtime.capture_authorized(&controls.source, &identity,
                || panic!("denied scope reached acquisition")), CaptureOutcome::Denied(reason) if reason == expected)
            );
        }
        assert_eq!(controls.runtime.accounts().acquired, 0);
        assert_eq!(
            controls
                .runtime
                .sink()
                .inspect(&controls.workspace)
                .unwrap()
                .observations,
            0
        );
    }

    #[test]
    fn rehearsal_configuration_rejects_unbounded_or_ambiguous_inputs() {
        for (pid, start, token, seconds) in [
            (0, 1, "w1", 10),
            (1, 0, "w1", 10),
            (1, 1, "", 10),
            (1, 1, "w1\0w2", 10),
            (1, 1, "w1", 0),
            (1, 1, "w1", 601),
        ] {
            assert!(RehearsalConfig::textedit(pid, start, token, seconds).is_err());
        }
        let first = RehearsalConfig::textedit(1, 1, "w1", 600).unwrap();
        let next_process = RehearsalConfig::textedit(1, 2, "w1", 600).unwrap();
        let next_window = RehearsalConfig::textedit(1, 1, "w2", 600).unwrap();
        assert_ne!(first.source().unwrap(), next_process.source().unwrap());
        assert_ne!(first.source().unwrap(), next_window.source().unwrap());
        assert!(!first.granted(&grant_policy(FIRST_SUPPORTED_BUNDLE)));
    }
}
